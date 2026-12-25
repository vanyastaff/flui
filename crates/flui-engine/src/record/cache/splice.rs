//! Splicing a cached [`ChunkRecording`] into a [`DrawSegment`] under an entry
//! scissor, SDF clip, clip chain, and whole-pixel origin shift (ADR-0306 §2).

use super::capture::{ArenaBases, ChunkRecording};
use crate::pixel_space::RootRect;
use crate::record::budget::{BudgetVec, RecordingBudget};
use crate::record::clip_slot::ClipSlot;
use crate::record::command_ir::{
    CachedImageDraw, DrawRun, DrawSegment, RecordedRun, ResidentMeshBatch, ResidentMeshDraw,
    ScissorRect, ShaderFill, TessellatedBatch,
};
use crate::record::ink::PixelBox;
use crate::record::instancing::GlyphInstance;
use crate::record::pixel_shift::{GridExtent, PixelOrigin, PixelShift, Shift};

/// The state a recording is spliced under: the scissor, SDF clip and clip
/// chain the chunk is entered with.
pub(crate) struct SpliceAmbient<'a> {
    pub(crate) scissor: ScissorRect,
    pub(crate) clip: ClipSlot,
    pub(crate) chain: &'a crate::record::clip_chain::ClipChain,
    /// The whole device pixels the chunk is entered at.
    pub(crate) origin: PixelOrigin,
}

impl DrawSegment {
    /// Appends `recording` as recording its chunk here, under `ambient`,
    /// would: every range rebased onto the arenas as they stand, every device
    /// position moved by the whole pixels between the origin it was recorded
    /// at and the one it is entered at, the first element of each arena
    /// merged by that arena's own rule, the ambient scissor, SDF clip and clip
    /// chain attached, and the glyphs outside the ambient scissor left out as
    /// recording culls them. Each arena grows through the recording budget, as a
    /// recording's would; a refusal is recorded on it and fails the frame.
    /// `scratch` is room the cull reuses from splice to splice.
    pub(crate) fn splice(
        &mut self,
        recording: &ChunkRecording,
        ambient: &SpliceAmbient<'_>,
        scratch: &mut Vec<usize>,
    ) {
        debug_assert!(
            recording.stands_under(ambient.chain),
            "a chunk is recorded again under a clip its strokes do not stand under"
        );
        let Self {
            budget: _,
            rect_batch: _,
            elliptical_rect_batch: _,
            circle_batch: _,
            arc_batch: _,
            shadow_batch: _,
            linear_gradient_batch: _,
            radial_gradient_batch: _,
            sweep_gradient_batch: _,
            current_gradient_stops: _,
            gradient_mesh_vertices: _,
            gradient_mesh_indices: _,
            vertices: _,
            indices: _,
            tess_batches: _,
            resident_mesh_instances: _,
            resident_mesh_batches: _,
            glyph_batch: _,
            glyph_scissors: _,
            rect_scissors: _,
            elliptical_rect_scissors: _,
            circle_scissors: _,
            arc_scissors: _,
            shadow_scissors: _,
            linear_gradient_runs: _,
            radial_gradient_runs: _,
            sweep_gradient_runs: _,
            cached_images: _,
            external_images: _,
            shader_fills: _,
            textured_mesh_vertices: _,
            textured_mesh_indices: _,
            takes_stripes: _,
            attachment_to_root: _,
            clip_table: _,
            runs: _,
            record_error: _,
        } = &*self;
        let ChunkRecording {
            rects,
            elliptical_rects,
            circles,
            arcs,
            shadows,
            linear_gradients,
            radial_gradients,
            sweep_gradients,
            glyphs,
            stops,
            mesh_vertices,
            mesh_indices,
            vertices,
            indices,
            tess_batches,
            grown_batch,
            resident_mesh_instances,
            resident_mesh_batches,
            grown_resident_batch,
            glyph_scissors,
            rect_scissors,
            elliptical_rect_scissors,
            circle_scissors,
            arc_scissors,
            shadow_scissors,
            linear_gradient_runs,
            radial_gradient_runs,
            sweep_gradient_runs,
            cached_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            runs,
            clip,
            cut: _,
            origin,
            farthest: _,
            glyph_placements: _,
            glyph_extent,
            bytes: _,
        } = recording;
        if self.budget.error().is_some() {
            return;
        }
        // The u32 offsets an arena's elements hold, refused past u32 as a
        // recording refuses them.
        let mut offsets = [0_u32; 8];
        for (slot, (resource, base, added, limit)) in offsets.iter_mut().zip([
            (
                "gradient stops",
                self.current_gradient_stops.len(),
                stops.len(),
                crate::record::batches::GRADIENT_STOPS_PER_SEGMENT,
            ),
            (
                "gradient mesh vertices",
                self.gradient_mesh_vertices.len(),
                mesh_vertices.len(),
                u32::MAX as usize,
            ),
            (
                "gradient mesh indices",
                self.gradient_mesh_indices.len(),
                mesh_indices.len(),
                u32::MAX as usize,
            ),
            (
                "tessellated vertices",
                self.vertices.len(),
                vertices.len(),
                u32::MAX as usize,
            ),
            (
                "tessellated indices",
                self.indices.len(),
                indices.len(),
                u32::MAX as usize,
            ),
            (
                "resident mesh instances",
                self.resident_mesh_instances.len(),
                resident_mesh_instances.len(),
                u32::MAX as usize,
            ),
            (
                "textured mesh vertices",
                self.textured_mesh_vertices.len(),
                textured_mesh_vertices.len(),
                u32::MAX as usize,
            ),
            (
                "textured mesh indices",
                self.textured_mesh_indices.len(),
                textured_mesh_indices.len(),
                u32::MAX as usize,
            ),
        ]) {
            let total = base.saturating_add(added);
            // The base is at most the total, so a total within `limit`
            // (itself at most `u32::MAX`) holds it.
            let (Ok(base), true) = (u32::try_from(base), total <= limit) else {
                self.record_limit(resource, total, limit);
                return;
            };
            *slot = base;
        }
        let [
            stop_base,
            mesh_vertex_base,
            mesh_index_base,
            vertex_base,
            index_base,
            resident_instance_base,
            textured_vertex_base,
            textured_index_base,
        ] = offsets;
        let entry = ambient.clip;
        let bases = ArenaBases {
            rects: self.rect_batch.instances.len(),
            elliptical_rects: self.elliptical_rect_batch.instances.len(),
            circles: self.circle_batch.instances.len(),
            arcs: self.arc_batch.instances.len(),
            shadows: self.shadow_batch.instances.len(),
            linear_gradients: self.linear_gradient_batch.instances.len(),
            radial_gradients: self.radial_gradient_batch.instances.len(),
            sweep_gradients: self.sweep_gradient_batch.instances.len(),
            tess_batches: self.tess_batches.len(),
            resident_mesh_batches: self.resident_mesh_batches.len(),
            cached_images: self.cached_images.len(),
            external_images: self.external_images.len(),
            shader_fills: self.shader_fills.len(),
            glyphs: self.glyph_batch.instances.len(),
        };

        // Every device position moves from where the chunk was recorded to
        // where it is entered; scissors and clips are the entry's already.
        let shift = origin.shift_to(ambient.origin);
        // The rest of the draws hold their clip whole, and leave the table as it is.
        let names_an_entry = !(rects.is_empty()
            && elliptical_rects.is_empty()
            && circles.is_empty()
            && arcs.is_empty()
            && shadows.is_empty()
            && linear_gradients.is_empty()
            && radial_gradients.is_empty()
            && sweep_gradients.is_empty()
            && glyphs.is_empty()
            && cached_images.is_empty());
        let clip_id = if names_an_entry {
            self.clip_table
                .intern(entry)
                .expect("BUG: caller ensures segment clip_table has room before splice")
        } else {
            0
        };
        if shift.is_none() && clip_id == 0 && clip.is_none() {
            self.rect_batch
                .instances
                .extend_from_slice(&mut self.budget, rects);
        } else {
            self.rect_batch.instances.extend(
                &mut self.budget,
                rects
                    .iter()
                    .map(|&instance| moved(instance, shift).with_clip_id(clip_id)),
            );
        }
        if shift.is_none() && clip_id == 0 && clip.is_none() {
            self.elliptical_rect_batch
                .instances
                .extend_from_slice(&mut self.budget, elliptical_rects);
        } else {
            self.elliptical_rect_batch.instances.extend(
                &mut self.budget,
                elliptical_rects
                    .iter()
                    .map(|&instance| moved(instance, shift).with_clip_id(clip_id)),
            );
        }
        if shift.is_none() && clip_id == 0 && clip.is_none() {
            self.circle_batch
                .instances
                .extend_from_slice(&mut self.budget, circles);
        } else {
            self.circle_batch.instances.extend(
                &mut self.budget,
                circles
                    .iter()
                    .map(|&instance| moved(instance, shift).with_clip_id(clip_id)),
            );
        }
        if shift.is_none() && clip_id == 0 && clip.is_none() {
            self.arc_batch
                .instances
                .extend_from_slice(&mut self.budget, arcs);
        } else {
            self.arc_batch.instances.extend(
                &mut self.budget,
                arcs.iter()
                    .map(|&instance| moved(instance, shift).with_clip_id(clip_id)),
            );
        }
        self.shadow_batch.instances.extend(
            &mut self.budget,
            shadows
                .iter()
                .map(|&instance| moved(instance, shift).with_clip_id(clip_id)),
        );
        self.linear_gradient_batch.instances.extend(
            &mut self.budget,
            linear_gradients.iter().map(|&instance| {
                moved(instance, shift)
                    .with_stop_offset(instance.stop_offset + stop_base)
                    .with_clip_id(clip_id)
            }),
        );
        self.radial_gradient_batch.instances.extend(
            &mut self.budget,
            radial_gradients.iter().map(|&instance| {
                moved(instance, shift)
                    .with_stop_offset(instance.stop_offset + stop_base)
                    .with_clip_id(clip_id)
            }),
        );
        self.sweep_gradient_batch.instances.extend(
            &mut self.budget,
            sweep_gradients.iter().map(|&instance| {
                moved(instance, shift)
                    .with_stop_offset(instance.stop_offset + stop_base)
                    .with_clip_id(clip_id)
            }),
        );
        // A recording holds every glyph its chunk placed; the ones wholly
        // outside the entry scissor are left out here, as recording the
        // chunk here would have left them out. A scissor that holds every
        // glyph's extent leaves out none, and costs no pass over them.
        let kept = match ambient.scissor {
            Some(scissor)
                if !glyphs.is_empty()
                    && glyph_extent.is_none_or(|extent| !holds(scissor, moved(extent, shift)))
                    && kept_glyphs(glyphs, shift, scissor, scratch) =>
            {
                Some(scratch.as_slice())
            }
            _ => None,
        };
        let placed = |glyph: GlyphInstance| {
            moved(glyph, shift)
                .with_stops_after(stop_base)
                .with_clip_id(clip_id)
        };
        let headers_stay = stop_base == 0 || stops.is_empty();
        match &kept {
            None => {
                if shift.is_none() && clip_id == 0 && clip.is_none() && headers_stay {
                    self.glyph_batch
                        .instances
                        .extend_from_slice(&mut self.budget, glyphs);
                } else {
                    self.glyph_batch
                        .instances
                        .extend(&mut self.budget, glyphs.iter().copied().map(placed));
                }
            }
            Some(kept) => self.glyph_batch.instances.extend(
                &mut self.budget,
                glyphs
                    .iter()
                    .zip(kept.windows(2))
                    .filter(|(_, counts)| counts[1] > counts[0])
                    .map(|(&glyph, _)| placed(glyph)),
            ),
        }
        self.current_gradient_stops
            .extend_from_slice(&mut self.budget, stops);
        // Unit-square coordinates, which the instance places.
        self.gradient_mesh_vertices
            .extend_from_slice(&mut self.budget, mesh_vertices);
        self.gradient_mesh_indices.extend(
            &mut self.budget,
            mesh_indices.iter().map(|&index| index + mesh_vertex_base),
        );
        extend_moved(&mut self.budget, &mut self.vertices, vertices, shift);
        self.indices.extend(
            &mut self.budget,
            indices.iter().map(|&index| index + vertex_base),
        );
        if headers_stay {
            extend_moved(
                &mut self.budget,
                &mut self.resident_mesh_instances,
                resident_mesh_instances,
                shift,
            );
        } else {
            let placed = |&draw: &ResidentMeshDraw| moved(draw, shift).with_stops_after(stop_base);
            self.resident_mesh_instances
                .extend(&mut self.budget, resident_mesh_instances.iter().map(placed));
        }
        self.cached_images.extend(
            &mut self.budget,
            cached_images.iter().map(|draw| CachedImageDraw {
                scissor: ambient.scissor,
                instance: moved(draw.instance, shift).with_clip_id(clip_id),
                ..draw.clone()
            }),
        );
        self.textured_mesh_vertices
            .extend_from_slice(&mut self.budget, textured_mesh_vertices);
        self.textured_mesh_indices.extend(
            &mut self.budget,
            (textured_mesh_indices.iter()).map(|&index| index + textured_vertex_base),
        );
        let index_bases = [mesh_index_base, textured_index_base];
        let entered_through = ambient.chain.form_through(self.attachment_to_root);
        self.shader_fills.extend(
            &mut self.budget,
            shader_fills.iter().map(|fill| {
                let placed = ShaderFill {
                    paint: (fill.paint)
                        .with_first_stop(|first| first.checked_add(stop_base))
                        .expect("BUG: a segment's stops are counted in u32"),
                    scissor: ambient.scissor,
                    clip: entry,
                    translate: moved(fill.translate, shift),
                    geometry: (fill.geometry)
                        .rebased(index_bases, u32::checked_add)
                        .expect("BUG: the arena's total was held to u32"),
                    ..fill.clone()
                };
                placed.under(entered_through)
            }),
        );

        // A chunk kept opens no scissor of its own, so each of its regions
        // is the entry scissor intersected with none: the entry scissor.
        for region in glyph_scissors {
            let count = match &kept {
                None => region.count,
                Some(kept) => {
                    let start = region.start as usize;
                    kept_count(kept, start..start + region.count as usize)
                }
            };
            if count > 0 {
                Self::push_scissor_span(
                    &mut self.budget,
                    &mut self.glyph_scissors,
                    ambient.scissor,
                    count,
                );
            }
        }
        for (regions, captured) in [
            (&mut self.rect_scissors, rect_scissors),
            (&mut self.elliptical_rect_scissors, elliptical_rect_scissors),
            (&mut self.circle_scissors, circle_scissors),
            (&mut self.arc_scissors, arc_scissors),
            (&mut self.shadow_scissors, shadow_scissors),
        ] {
            for region in captured {
                Self::push_scissor_span(&mut self.budget, regions, ambient.scissor, region.count);
            }
        }
        for (gradient_runs, captured) in [
            (&mut self.linear_gradient_runs, linear_gradient_runs),
            (&mut self.radial_gradient_runs, radial_gradient_runs),
            (&mut self.sweep_gradient_runs, sweep_gradient_runs),
        ] {
            for run in captured {
                let mesh = run
                    .mesh
                    .as_ref()
                    .map(|mesh| mesh.start + mesh_index_base..mesh.end + mesh_index_base);
                Self::push_gradient_span(
                    &mut self.budget,
                    gradient_runs,
                    ambient.scissor,
                    run.blend,
                    run.count,
                    mesh,
                    run.single_coverage,
                );
            }
        }

        // Tessellated batches, then the runs. A first batch the chunk began
        // with (one that grew the batch before it, or the first of its first
        // run) may merge into the segment's last batch as it did, or did not,
        // where it was recorded. The batches after it are appended as the
        // runs that name them come up, so that the first batch of a run after
        // one the cull emptied meets the merge rule as it would recorded here.
        let rebase_batch = |batch: &TessellatedBatch| TessellatedBatch {
            scissor: ambient.scissor,
            clip: entry,
            index_start: batch.index_start + index_base,
            ..batch.clone()
        };
        let rebase_resident_batch = |batch: &ResidentMeshBatch| ResidentMeshBatch {
            scissor: ambient.scissor,
            clip: entry,
            instance_start: batch.instance_start + resident_instance_base,
            ..batch.clone()
        };
        let ink_here = |ink: PixelBox| recording.ink_at(ink, shift, ambient.scissor);
        let mut captured_runs = runs.iter().map(|run| (run.kind.clone(), ink_here(run.ink)));
        let mut pending: Option<(DrawRun, Option<PixelBox>)> = None;
        let first_kind = runs.first().map(|run| &run.kind);
        let leads = grown_batch.is_some()
            || matches!(first_kind, Some(DrawRun::Tess(range)) if range.start == 0);
        let leads_resident = grown_resident_batch.is_some()
            || matches!(first_kind, Some(DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range)) if range.start == 0);
        // How many of the recording's batches are appended, and how many of
        // those a batch before them absorbed, each moving every later batch
        // down one.
        let mut appended = 0;
        let mut absorbed = 0;
        let mut resident_appended = 0;
        let mut resident_absorbed = 0;
        // A first batch that grew the one before it is in no run of the
        // recording.
        if leads && let Some(first) = tess_batches.first() {
            let mut ink = grown_batch.and_then(ink_here);
            if grown_batch.is_none()
                && let Some((DrawRun::Tess(range), reach)) = captured_runs.next()
            {
                ink = reach;
                if range.end > 1 {
                    pending = Some((DrawRun::Tess(1..range.end), reach));
                }
            }
            if !self.push_tess_batch_apart(rebase_batch(first), ambient.chain, ink) {
                absorbed += 1;
            }
            appended = 1;
        } else if leads_resident && let Some(first) = resident_mesh_batches.first() {
            let mut ink = grown_resident_batch.and_then(ink_here);
            if grown_resident_batch.is_none()
                && let Some((run @ (DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_)), reach)) =
                    captured_runs.next()
            {
                ink = reach;
                let range = run.range();
                if range.end > 1 {
                    pending = Some((run.with_range(1..range.end), reach));
                }
            }
            if !self.push_resident_mesh_batch_apart(
                rebase_resident_batch(first),
                ambient.chain,
                ink,
            ) {
                resident_absorbed += 1;
            }
            resident_appended = 1;
        }
        let first = pending.or_else(|| captured_runs.next());
        // The first run, and a run after one the cull emptied, merge by the
        // recording rule, as recorded here they would; the runs between were
        // recorded apart and stay apart.
        let mut merges = true;
        let mut after_cull = false;
        for (mut run, ink) in first.into_iter().chain(captured_runs) {
            if let DrawRun::Tess(range) = &mut run {
                let end = range.end.min(tess_batches.len());
                if after_cull && range.start == appended && appended < end {
                    if !self.push_tess_batch_apart(
                        rebase_batch(&tess_batches[appended]),
                        ambient.chain,
                        ink,
                    ) {
                        absorbed += 1;
                    }
                    appended += 1;
                    range.start += 1;
                    // The run its batch recorded is the one the rest of the
                    // range merges into.
                    merges = range.start < range.end;
                    after_cull = false;
                }
                if appended < end {
                    self.tess_batches.extend(
                        &mut self.budget,
                        tess_batches[appended..end].iter().map(rebase_batch),
                    );
                    appended = end;
                }
            } else if let DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) = &mut run {
                let end = range.end.min(resident_mesh_batches.len());
                if after_cull && range.start == resident_appended && resident_appended < end {
                    if !self.push_resident_mesh_batch_apart(
                        rebase_resident_batch(&resident_mesh_batches[resident_appended]),
                        ambient.chain,
                        ink,
                    ) {
                        resident_absorbed += 1;
                    }
                    resident_appended += 1;
                    range.start += 1;
                    merges = range.start < range.end;
                    after_cull = false;
                }
                if resident_appended < end {
                    self.resident_mesh_batches.extend(
                        &mut self.budget,
                        resident_mesh_batches[resident_appended..end]
                            .iter()
                            .map(rebase_resident_batch),
                    );
                    resident_appended = end;
                }
            }
            match rebased_run(&run, bases, absorbed, resident_absorbed, kept) {
                None if matches!(run, DrawRun::Glyph(_) | DrawRun::GradientGlyph(_)) => {
                    merges = true;
                    after_cull = true;
                }
                None => {}
                Some(DrawRun::ShaderFill(range)) => {
                    self.record_fills(range, ambient.chain, ink);
                    merges = false;
                    after_cull = false;
                }
                Some(kind) if merges => {
                    self.record_measured_run(kind, ambient.chain, ink);
                    merges = false;
                    after_cull = false;
                }
                Some(kind) => {
                    after_cull = false;
                    let single_coverage_steps = self
                        .run_single_coverage_steps(&kind)
                        .min(crate::device::samples::SingleCoverage::MAX_STEPS_PER_PASS)
                        as u16;
                    self.runs.push(
                        &mut self.budget,
                        RecordedRun {
                            kind,
                            clip: ambient.chain.clone(),
                            single_coverage_steps,
                            ink,
                            uncut: false,
                        },
                    );
                }
            }
        }
        if appended < tess_batches.len() {
            self.tess_batches.extend(
                &mut self.budget,
                tess_batches[appended..].iter().map(rebase_batch),
            );
        }
        if resident_appended < resident_mesh_batches.len() {
            self.resident_mesh_batches.extend(
                &mut self.budget,
                resident_mesh_batches[resident_appended..]
                    .iter()
                    .map(rebase_resident_batch),
            );
        }
    }

    /// Pushes `batch` by the recording rule (`push_tess_batch`) and answers
    /// whether it stands apart: `false` when the segment's last batch
    /// absorbed it.
    fn push_tess_batch_apart(
        &mut self,
        batch: TessellatedBatch,
        chain: &crate::record::clip_chain::ClipChain,
        ink: Option<PixelBox>,
    ) -> bool {
        let before = self.tess_batches.len();
        self.push_tess_batch(batch, chain, ink);
        self.tess_batches.len() != before
    }

    /// Pushes `batch` by the recording rule (`push_resident_mesh_batch`) and
    /// answers whether it stands apart: `false` when the segment's last batch
    /// absorbed it.
    fn push_resident_mesh_batch_apart(
        &mut self,
        batch: ResidentMeshBatch,
        chain: &crate::record::clip_chain::ClipChain,
        ink: Option<PixelBox>,
    ) -> bool {
        let before = self.resident_mesh_batches.len();
        self.push_resident_mesh_batch(batch, chain, ink);
        self.resident_mesh_batches.len() != before
    }
}

/// `run` rebased by `bases`, a tessellated range moved down by the
/// `absorbed` batches before it; a glyph range takes the glyphs `kept` keeps
/// of it, and one that keeps none leaves no run (`None`), as does an empty
/// range.
fn rebased_run(
    run: &DrawRun,
    bases: ArenaBases,
    absorbed: usize,
    resident_absorbed: usize,
    kept: Option<&[usize]>,
) -> Option<DrawRun> {
    let range = match (kept, run) {
        (Some(kept), DrawRun::Glyph(range) | DrawRun::GradientGlyph(range)) => {
            kept[range.start]..kept[range.end]
        }
        _ => run.range(),
    };
    if range.is_empty() {
        return None;
    }
    // An absorbed batch merged into one at a lower index, so the batches
    // after it sit no lower than the base less the absorbed: no underflow.
    let base = bases.of(run);
    let (start, end) = match run {
        DrawRun::Tess(_) => (range.start + base - absorbed, range.end + base - absorbed),
        DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => (
            range.start + base - resident_absorbed,
            range.end + base - resident_absorbed,
        ),
        _ => (range.start + base, range.end + base),
    };
    Some(run.with_range(start..end))
}

/// Which of `glyphs`, each moved by `shift`, a recording here would have
/// kept under `scissor`, written into `kept`: for each index `i`, how many
/// glyphs before `i` are kept, so `kept[i + 1] > kept[i]` keeps glyph `i` and
/// a range `a..b` of the recording's glyphs is `kept[a]..kept[b]` of the ones
/// spliced. `false`, and `kept` left as it was, when the scissor leaves out
/// none.
fn kept_glyphs(
    glyphs: &[GlyphInstance],
    shift: Option<PixelShift>,
    scissor: RootRect,
    kept: &mut Vec<usize>,
) -> bool {
    let outside = |glyph: &GlyphInstance| outside_scissor(&moved(*glyph, shift), Some(scissor));
    let Some(first) = glyphs.iter().position(outside) else {
        return false;
    };
    kept.clear();
    kept.extend(0..=first);
    // Glyph `first` is left out.
    let mut count = first;
    kept.push(count);
    for glyph in &glyphs[first + 1..] {
        if !outside(glyph) {
            count += 1;
        }
        kept.push(count);
    }
    true
}

/// How many of the glyphs in `range` `kept` keeps.
fn kept_count(kept: &[usize], range: std::ops::Range<usize>) -> u32 {
    u32::try_from(kept[range.end] - kept[range.start])
        .expect("BUG: a region keeps at most the glyphs it counts in u32")
}

/// Whether recording `glyph` under `scissor` would have left it out: the
/// cull of `batches/text.rs`, by the same rule for both grid and field
/// (affine/MSDF) placements.
fn outside_scissor(glyph: &GlyphInstance, scissor: ScissorRect) -> bool {
    match crate::record::batches::field_quad_bounds(
        glyph.transform,
        [glyph.origin[0], glyph.origin[1]],
        glyph.dst_rect,
    ) {
        Some((x, y, w, h)) => crate::record::batches::outside_scissor(scissor, x, y, w, h),
        None => true,
    }
}

/// Whether `scissor` holds every pixel of `extent`, so it culls no glyph
/// inside it.
fn holds(scissor: RootRect, extent: GridExtent) -> bool {
    // Whole pixels, exact in `f64`, as `outside_scissor` reads them.
    let [x, y, w, h] = extent.0.map(f64::from);
    scissor.holds(x, y, w, h)
}

/// `item` moved by `shift`, or as it is when there is none.
fn moved<T: Shift>(item: T, shift: Option<PixelShift>) -> T {
    match shift {
        Some(by) => item.shifted(by),
        None => item,
    }
}

/// Appends `items`, each moved by `shift`; a copy when there is none.
fn extend_moved<T: Shift>(
    budget: &mut RecordingBudget,
    arena: &mut BudgetVec<T>,
    items: &[T],
    shift: Option<PixelShift>,
) {
    match shift {
        Some(by) => arena.extend(budget, items.iter().map(|&item| item.shifted(by))),
        None => arena.extend_from_slice(budget, items),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel_space::RootRect;
    use crate::record::instancing::{GlyphPage, GlyphPageKind};

    #[test]
    fn outside_scissor_culls_affine_glyphs_like_recording() {
        let scissor = Some(RootRect::new(0, 0, 100, 100));
        let mask = |origin: [f32; 2]| {
            GlyphInstance::with_rgba(
                [0.0, 0.0, 10.0, 10.0],
                [0; 2],
                GlyphPage::new(GlyphPageKind::Mask),
                [1.0; 4],
            )
            .with_affine([2.0, 0.0, 0.0, 2.0], origin)
        };
        let inside = mask([20.0, 20.0]);
        assert!(!outside_scissor(&inside, scissor));

        let outside = mask([200.0, 20.0]);
        assert!(outside_scissor(&outside, scissor));

        let non_finite = mask([f32::NAN, 20.0]);
        assert!(outside_scissor(&non_finite, scissor));
    }
}
