//! Splicing a cached [`ChunkRecording`] into a [`DrawSegment`] under an entry
//! scissor, SDF clip, clip chain, and whole-pixel origin shift (ADR-0306 §2).

mod runs;

use super::capture::{ArenaBases, ChunkRecording, ColdChunkArenas};
use crate::pixel_space::RootRect;
use crate::record::budget::{BudgetVec, RecordingBudget};
use crate::record::clip_slot::ClipSlot;
use crate::record::command_ir::{
    CachedImageDraw, DrawRun, DrawSegment, ResidentMeshDraw, ScissorRect, ShaderFill,
};
use crate::record::glyph_quad::{GlyphInstance, GlyphQuad};
use crate::record::ink::PixelBox;
use crate::record::instancing::PlacedGlyphInstance;
use crate::record::pixel_shift::{GridExtent, PixelOrigin, PixelShift, moved};

/// The state a recording is spliced under: the scissor, SDF clip and clip
/// chain the chunk is entered with.
pub(crate) struct SpliceAmbient<'a> {
    pub(crate) scissor: ScissorRect,
    /// The pixels the chunk can change here, which the glyphs outside of are left out.
    pub(crate) shown: ScissorRect,
    pub(crate) clip: ClipSlot,
    pub(crate) chain: &'a crate::record::clip_chain::ClipChain,
    /// The whole device pixels the chunk is entered at.
    pub(crate) origin: PixelOrigin,
}

/// Where the `u32` offsets the recording's elements hold begin in the segment.
struct Offsets {
    stops: u32,
    gradient_mesh_vertices: u32,
    gradient_mesh_indices: u32,
    vertices: u32,
    indices: u32,
    resident_mesh_instances: u32,
    textured_mesh_vertices: u32,
    textured_mesh_indices: u32,
}

/// One splice: a recording, the state it is entered under, and what each of
/// its elements becomes there.
struct Placing<'a> {
    recording: &'a ChunkRecording,
    ambient: &'a SpliceAmbient<'a>,
    /// How far every device position moves, from where the chunk was recorded
    /// to where it is entered; scissors and clips are the entry's already.
    shift: Option<PixelShift>,
    /// The entry's SDF clip in the segment's clip table.
    clip_id: u32,
    offsets: Offsets,
    /// The glyphs the pixels the chunk can change leave, as [`KeptGlyphCounts`] counts them;
    /// `None` where it leaves all.
    kept_glyph_counts: Option<KeptGlyphCounts<'a>>,
}

impl Placing<'_> {
    /// Whether an instance that names no gradient stop is the same in the
    /// segment as in the recording, so the recording's are copied whole.
    fn leaves_instances(&self) -> bool {
        self.shift.is_none() && self.clip_id == 0 && !self.recording.had_clip
    }

    /// Whether every stop of the recording keeps its index.
    fn leaves_stops(&self) -> bool {
        self.offsets.stops == 0
            || self
                .recording
                .cold
                .as_deref()
                .is_none_or(|cold| cold.stops.is_empty())
    }

    /// The pixels `ink`, of draws of the recording, covers here
    /// ([`ChunkRecording::ink_at`]).
    fn ink(&self, ink: PixelBox) -> Option<PixelBox> {
        self.recording.ink_at(ink, self.shift, self.ambient.scissor)
    }
}

/// Every arena of a segment and every field of a recording, by the step of
/// [`DrawSegment::splice`] that takes it. A new one does not compile before it
/// is named here. That the step then takes it the compiler does not check: one
/// it leaves out is missing from every spliced chunk.
const _: fn(&DrawSegment, &ChunkRecording, &ColdChunkArenas) = |segment, recording, cold| {
    let DrawSegment {
        budget: _,
        clip_table: _,
        record_error: _,
        // `splice_instances`
        rect_batch: _,
        elliptical_rect_batch: _,
        arc_batch: _,
        shadow_batch: _,
        linear_gradient_batch: _,
        radial_gradient_batch: _,
        sweep_gradient_batch: _,
        glyph_batch: _,
        placed_glyph_batch: _,
        // `splice_geometry`
        current_gradient_stops: _,
        gradient_mesh_vertices: _,
        gradient_mesh_indices: _,
        vertices: _,
        indices: _,
        resident_mesh_instances: _,
        // `splice_images_and_fills`. A chunk that draws an external image is not
        // kept, and `takes_stripes` and `has_edges` are told of the whole segment once the frame is
        // recorded. The panes of glass among the draws are the segment's own.
        cached_images: _,
        external_images: _,
        shader_fills: _,
        textured_mesh_vertices: _,
        textured_mesh_indices: _,
        takes_stripes: _,
        has_edges: _,
        parted: _,
        shown_beneath: _,
        // `splice_regions`
        glyph_scissors: _,
        placed_glyph_scissors: _,
        rect_scissors: _,
        elliptical_rect_scissors: _,
        arc_scissors: _,
        shadow_scissors: _,
        linear_gradient_runs: _,
        radial_gradient_runs: _,
        sweep_gradient_runs: _,
        // `splice_runs`
        tess_batches: _,
        resident_mesh_batches: _,
        runs: _,
    } = segment;
    let ChunkRecording {
        rects: _,
        elliptical_rects: _,
        glyphs: _,
        glyph_scissors: _,
        rect_scissors: _,
        elliptical_rect_scissors: _,
        cached_images: _,
        runs: _,
        cold: _,
        had_clip: _,
        cut: _,
        origin: _,
        window: _,
        farthest: _,
        glyph_placements: _,
        glyph_extent: _,
        bytes: _,
    } = recording;
    let ColdChunkArenas {
        // `splice_instances`
        arcs: _,
        shadows: _,
        linear_gradients: _,
        radial_gradients: _,
        sweep_gradients: _,
        placed_glyphs: _,
        // `splice_geometry`
        stops: _,
        mesh_vertices: _,
        mesh_indices: _,
        vertices: _,
        indices: _,
        resident_mesh_instances: _,
        // `splice_images_and_fills`
        shader_fills: _,
        textured_mesh_vertices: _,
        textured_mesh_indices: _,
        // `splice_regions`
        placed_glyph_scissors: _,
        arc_scissors: _,
        shadow_scissors: _,
        linear_gradient_runs: _,
        radial_gradient_runs: _,
        sweep_gradient_runs: _,
        // `splice_runs`
        tess_batches: _,
        grown_batch: _,
        resident_mesh_batches: _,
        grown_resident_batch: _,
    } = cold;
};

impl DrawSegment {
    /// Appends `recording` as recording its chunk here, under `ambient`,
    /// would: every range rebased onto the arenas as they stand, every device
    /// position moved by the whole pixels between the origin it was recorded
    /// at and the one it is entered at, the first element of each arena
    /// merged by that arena's own rule, the ambient scissor, SDF clip and clip
    /// chain attached, and the glyphs outside the pixels it can change left out as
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
        if self.budget.has_failed() {
            return;
        }
        let Some(offsets) = self.offsets_for(recording) else {
            return;
        };
        let bases = self.arena_bases();
        let shift = recording.origin.shift_to(ambient.origin);
        let at = Placing {
            recording,
            ambient,
            shift,
            clip_id: self.clip_id_for(recording, ambient.clip),
            offsets,
            kept_glyph_counts: kept_under(recording, shift, ambient.shown, scratch),
        };
        self.splice_instances(&at);
        self.splice_geometry(&at);
        self.splice_images_and_fills(&at);
        self.splice_regions(&at);
        self.splice_runs(&at, bases);
    }

    /// Where the offsets `recording`'s elements hold begin here; `None`, with
    /// the refusal recorded, where one would pass `u32` or its arena's own
    /// limit, as recording the chunk would be refused.
    fn offsets_for(&mut self, recording: &ChunkRecording) -> Option<Offsets> {
        const ANY: usize = u32::MAX as usize;
        let cold = recording.cold.as_deref();
        Some(Offsets {
            stops: self.offset(
                "gradient stops",
                self.current_gradient_stops.len(),
                cold.map_or(0, |c| c.stops.len()),
                crate::record::batches::GRADIENT_STOPS_PER_SEGMENT,
            )?,
            gradient_mesh_vertices: self.offset(
                "gradient mesh vertices",
                self.gradient_mesh_vertices.len(),
                cold.map_or(0, |c| c.mesh_vertices.len()),
                ANY,
            )?,
            gradient_mesh_indices: self.offset(
                "gradient mesh indices",
                self.gradient_mesh_indices.len(),
                cold.map_or(0, |c| c.mesh_indices.len()),
                ANY,
            )?,
            vertices: self.offset(
                "tessellated vertices",
                self.vertices.len(),
                cold.map_or(0, |c| c.vertices.len()),
                ANY,
            )?,
            indices: self.offset(
                "tessellated indices",
                self.indices.len(),
                cold.map_or(0, |c| c.indices.len()),
                ANY,
            )?,
            resident_mesh_instances: self.offset(
                "resident mesh instances",
                self.resident_mesh_instances.len(),
                cold.map_or(0, |c| c.resident_mesh_instances.len()),
                ANY,
            )?,
            textured_mesh_vertices: self.offset(
                "textured mesh vertices",
                self.textured_mesh_vertices.len(),
                cold.map_or(0, |c| c.textured_mesh_vertices.len()),
                ANY,
            )?,
            textured_mesh_indices: self.offset(
                "textured mesh indices",
                self.textured_mesh_indices.len(),
                cold.map_or(0, |c| c.textured_mesh_indices.len()),
                ANY,
            )?,
        })
    }

    /// `base` as the offset `added` more elements of `resource` begin at;
    /// `None`, with the refusal recorded, where they end past `limit`, itself
    /// at most `u32::MAX`.
    fn offset(
        &mut self,
        resource: &'static str,
        base: usize,
        added: usize,
        limit: usize,
    ) -> Option<u32> {
        let total = base.saturating_add(added);
        if total > limit {
            self.record_limit(resource, total, limit);
            return None;
        }
        Some(u32::try_from(base).expect("BUG: a base is at most its total, which `limit` holds"))
    }

    /// The length of each arena a run indexes.
    pub(crate) fn arena_bases(&self) -> ArenaBases {
        ArenaBases {
            rects: self.rect_batch.instances.len(),
            elliptical_rects: self.elliptical_rect_batch.instances.len(),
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
            placed_glyphs: self.placed_glyph_batch.instances.len(),
        }
    }

    /// The index of `clip` in the segment's clip table, which takes it in where
    /// `recording` holds an instance that names its clip by index. The rest of
    /// the draws hold their clip whole, and leave the table as it is.
    fn clip_id_for(&mut self, recording: &ChunkRecording, clip: ClipSlot) -> u32 {
        let cold_empty = recording.cold.as_deref().is_none_or(|cold| {
            cold.arcs.is_empty()
                && cold.shadows.is_empty()
                && cold.linear_gradients.is_empty()
                && cold.radial_gradients.is_empty()
                && cold.sweep_gradients.is_empty()
                && cold.placed_glyphs.is_empty()
        });
        let names_an_entry = !(recording.rects.is_empty()
            && recording.elliptical_rects.is_empty()
            && recording.glyphs.is_empty()
            && recording.cached_images.is_empty()
            && cold_empty);
        if names_an_entry {
            self.clip_table
                .intern(clip)
                .expect("BUG: caller ensures segment clip_table has room before splice")
        } else {
            0
        }
    }

    /// Appends the instances of the analytic shapes, the gradients and the
    /// glyphs.
    fn splice_instances(&mut self, at: &Placing<'_>) {
        let ChunkRecording {
            rects,
            elliptical_rects,
            glyphs,
            cold,
            ..
        } = at.recording;
        let (shift, clip_id, stops) = (at.shift, at.clip_id, at.offsets.stops);
        let budget = &mut self.budget;

        let same_plain = at.leaves_instances();
        extend_placed(
            budget,
            &mut self.rect_batch.instances,
            rects,
            same_plain,
            |shape| moved(shape, shift).with_clip_id(clip_id),
        );
        extend_placed(
            budget,
            &mut self.elliptical_rect_batch.instances,
            elliptical_rects,
            same_plain,
            |shape| moved(shape, shift).with_clip_id(clip_id),
        );
        extend_kept(
            budget,
            &mut self.glyph_batch.instances,
            glyphs,
            at.kept_glyph_counts
                .map(|kept_glyph_counts| kept_glyph_counts.glyphs),
            same_plain,
            |glyph: GlyphInstance| moved(glyph, shift).with_clip_id(clip_id),
        );

        let Some(cold) = cold.as_deref() else {
            return;
        };
        let ColdChunkArenas {
            arcs,
            shadows,
            linear_gradients,
            radial_gradients,
            sweep_gradients,
            placed_glyphs,
            ..
        } = cold;
        extend_placed(
            budget,
            &mut self.arc_batch.instances,
            arcs,
            same_plain,
            |shape| moved(shape, shift).with_clip_id(clip_id),
        );
        extend_placed(
            budget,
            &mut self.shadow_batch.instances,
            shadows,
            same_plain,
            |shape| moved(shape, shift).with_clip_id(clip_id),
        );

        let same = same_plain && at.leaves_stops();
        extend_placed(
            budget,
            &mut self.linear_gradient_batch.instances,
            linear_gradients,
            same,
            |shape| {
                moved(shape, shift)
                    .with_stop_offset(shape.stop_offset + stops)
                    .with_clip_id(clip_id)
            },
        );
        extend_placed(
            budget,
            &mut self.radial_gradient_batch.instances,
            radial_gradients,
            same,
            |shape| {
                moved(shape, shift)
                    .with_stop_offset(shape.stop_offset + stops)
                    .with_clip_id(clip_id)
            },
        );
        extend_placed(
            budget,
            &mut self.sweep_gradient_batch.instances,
            sweep_gradients,
            same,
            |shape| {
                moved(shape, shift)
                    .with_stop_offset(shape.stop_offset + stops)
                    .with_clip_id(clip_id)
            },
        );
        extend_kept(
            budget,
            &mut self.placed_glyph_batch.instances,
            placed_glyphs,
            at.kept_glyph_counts
                .map(|kept_glyph_counts| kept_glyph_counts.placed_glyphs),
            same,
            |glyph: PlacedGlyphInstance| {
                moved(glyph, shift)
                    .with_stops_after(stops)
                    .with_clip_id(clip_id)
            },
        );
    }

    /// Appends the gradient stops, and the triangles of gradients and paths.
    fn splice_geometry(&mut self, at: &Placing<'_>) {
        let Some(cold) = at.recording.cold.as_deref() else {
            return;
        };
        let ColdChunkArenas {
            stops,
            mesh_vertices,
            mesh_indices,
            vertices,
            indices,
            resident_mesh_instances,
            ..
        } = cold;
        let offsets = &at.offsets;
        let budget = &mut self.budget;
        self.current_gradient_stops.extend_from_slice(budget, stops);
        // Unit-square coordinates, which the instance places.
        self.gradient_mesh_vertices
            .extend_from_slice(budget, mesh_vertices);
        extend_offset(
            budget,
            &mut self.gradient_mesh_indices,
            mesh_indices,
            offsets.gradient_mesh_vertices,
        );
        let same = at.shift.is_none();
        extend_placed(budget, &mut self.vertices, vertices, same, |vertex| {
            moved(vertex, at.shift)
        });
        extend_offset(budget, &mut self.indices, indices, offsets.vertices);
        extend_placed(
            budget,
            &mut self.resident_mesh_instances,
            resident_mesh_instances,
            same && at.leaves_stops(),
            |draw: ResidentMeshDraw| moved(draw, at.shift).with_stops_after(offsets.stops),
        );
    }

    /// Appends the images, and the fills by an image or a program with their
    /// triangles.
    fn splice_images_and_fills(&mut self, at: &Placing<'_>) {
        let ChunkRecording {
            cached_images,
            cold,
            ..
        } = at.recording;
        let Placing {
            ambient, offsets, ..
        } = at;
        let budget = &mut self.budget;
        self.cached_images.extend(
            budget,
            cached_images.iter().map(|draw| CachedImageDraw {
                scissor: ambient.scissor,
                instance: moved(draw.instance, at.shift).with_clip_id(at.clip_id),
                ..draw.clone()
            }),
        );
        let Some(cold) = cold.as_deref() else {
            return;
        };
        let ColdChunkArenas {
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            ..
        } = cold;
        self.textured_mesh_vertices
            .extend_from_slice(budget, textured_mesh_vertices);
        extend_offset(
            budget,
            &mut self.textured_mesh_indices,
            textured_mesh_indices,
            offsets.textured_mesh_vertices,
        );
        let index_bases = [offsets.gradient_mesh_indices, offsets.textured_mesh_indices];
        let entered_through = ambient.chain.form();
        self.shader_fills.extend(
            budget,
            shader_fills.iter().map(|fill| {
                let placed = ShaderFill {
                    paint: (fill.paint)
                        .with_first_stop(|first| first.checked_add(offsets.stops))
                        .expect("BUG: a segment's stops are counted in u32"),
                    scissor: ambient.scissor,
                    clip: ambient.clip,
                    translate: moved(fill.translate, at.shift),
                    geometry: (fill.geometry)
                        .rebased(index_bases, u32::checked_add)
                        .expect("BUG: the arena's total was held to u32"),
                    ..fill.clone()
                };
                placed.under(entered_through)
            }),
        );
    }

    /// Appends the spans of instances that share a scissor. A chunk kept opens
    /// no scissor of its own, so each of its regions is the entry scissor
    /// intersected with none: the entry scissor.
    fn splice_regions(&mut self, at: &Placing<'_>) {
        let recording = at.recording;
        let scissor = at.ambient.scissor;
        let budget = &mut self.budget;
        let kept_glyphs = at
            .kept_glyph_counts
            .map(|kept_glyph_counts| kept_glyph_counts.glyphs);
        for region in &recording.glyph_scissors {
            let count = kept_glyphs.map_or(region.count, |kept| {
                let start = region.start as usize;
                kept_count(kept, start..start + region.count as usize)
            });
            if count > 0 {
                Self::push_scissor_span(budget, &mut self.glyph_scissors, scissor, count);
            }
        }
        for (regions, captured) in [
            (&mut self.rect_scissors, &*recording.rect_scissors),
            (
                &mut self.elliptical_rect_scissors,
                &*recording.elliptical_rect_scissors,
            ),
        ] {
            for region in captured {
                Self::push_scissor_span(budget, regions, scissor, region.count);
            }
        }
        let Some(cold) = recording.cold.as_deref() else {
            return;
        };
        let kept_placed = at
            .kept_glyph_counts
            .map(|kept_glyph_counts| kept_glyph_counts.placed_glyphs);
        for region in &cold.placed_glyph_scissors {
            let count = kept_placed.map_or(region.count, |kept| {
                let start = region.start as usize;
                kept_count(kept, start..start + region.count as usize)
            });
            if count > 0 {
                Self::push_scissor_span(budget, &mut self.placed_glyph_scissors, scissor, count);
            }
        }
        for (regions, captured) in [
            (&mut self.arc_scissors, &*cold.arc_scissors),
            (&mut self.shadow_scissors, &*cold.shadow_scissors),
        ] {
            for region in captured {
                Self::push_scissor_span(budget, regions, scissor, region.count);
            }
        }
        let index_base = at.offsets.gradient_mesh_indices;
        for (runs, captured) in [
            (&mut self.linear_gradient_runs, &*cold.linear_gradient_runs),
            (&mut self.radial_gradient_runs, &*cold.radial_gradient_runs),
            (&mut self.sweep_gradient_runs, &*cold.sweep_gradient_runs),
        ] {
            for run in captured {
                Self::push_gradient_span(
                    budget,
                    runs,
                    scissor,
                    run.blend,
                    run.count,
                    run.form.after_indices(index_base),
                    run.single_coverage,
                );
            }
        }
    }
}

/// Which glyphs of a recording a splice keeps: for each index `i` of a list, how many before `i`
/// it keeps, so `kept[i + 1] > kept[i]` keeps glyph `i` and a range `a..b` of the recording's is
/// `kept[a]..kept[b]` of the ones spliced.
#[derive(Clone, Copy, Debug)]
pub(super) struct KeptGlyphCounts<'a> {
    glyphs: &'a [usize],
    placed_glyphs: &'a [usize],
}

impl KeptGlyphCounts<'_> {
    /// What of its range `run` keeps; `None` for a run of no glyphs, which keeps all.
    pub(super) fn of(self, run: &DrawRun) -> Option<std::ops::Range<usize>> {
        let (kept, range) = match run {
            DrawRun::Glyph(range) => (self.glyphs, range),
            DrawRun::PlacedGlyph(range) | DrawRun::GradientGlyph(range) => {
                (self.placed_glyphs, range)
            }
            _ => return None,
        };
        Some(kept[range.start]..kept[range.end])
    }
}

/// The glyphs of `recording`, moved by `shift`, that `shown` leaves, counted in
/// `scratch`; `None` where it leaves all. A
/// recording holds the glyphs of its window; the ones wholly outside the
/// pixels the chunk can change are left out here, as recording the chunk here would have left
/// them out. A scissor that holds every glyph's extent leaves out none, and
/// costs no pass over them.
fn kept_under<'a>(
    recording: &ChunkRecording,
    shift: Option<PixelShift>,
    shown: ScissorRect,
    scratch: &'a mut Vec<usize>,
) -> Option<KeptGlyphCounts<'a>> {
    let shown = shown?;
    let holds_all = recording
        .glyph_extent
        .is_some_and(|extent| holds(shown, moved(extent, shift)));
    let placed_glyphs = recording
        .cold
        .as_deref()
        .map_or(&[][..], |cold| &cold.placed_glyphs);
    // Asked before a list is written: most splices leave out none.
    let leaves_out = !holds_all
        && (any_outside(&recording.glyphs, shift, shown)
            || any_outside(placed_glyphs, shift, shown));
    if !leaves_out {
        return None;
    }
    scratch.clear();
    count_kept(&recording.glyphs, shift, shown, scratch);
    let glyphs = scratch.len();
    count_kept(placed_glyphs, shift, shown, scratch);
    let (glyphs, placed_glyphs) = scratch.split_at(glyphs);
    Some(KeptGlyphCounts {
        glyphs,
        placed_glyphs,
    })
}

/// Whether `shown` leaves out one of `glyphs`, each moved by `shift`.
fn any_outside<T: GlyphQuad>(glyphs: &[T], shift: Option<PixelShift>, shown: RootRect) -> bool {
    glyphs
        .iter()
        .any(|&glyph| outside_scissor(&moved(glyph, shift), Some(shown)))
}

/// Appends to `kept` the counts [`KeptGlyphCounts`] holds of `glyphs`, each moved by `shift`, under
/// `shown`.
fn count_kept<T: GlyphQuad>(
    glyphs: &[T],
    shift: Option<PixelShift>,
    shown: RootRect,
    kept: &mut Vec<usize>,
) {
    kept.reserve(glyphs.len() + 1);
    kept.push(0);
    let mut count = 0;
    for &glyph in glyphs {
        count += usize::from(!outside_scissor(&moved(glyph, shift), Some(shown)));
        kept.push(count);
    }
}

/// How many of the glyphs in `range` `kept` keeps.
fn kept_count(kept: &[usize], range: std::ops::Range<usize>) -> u32 {
    u32::try_from(kept[range.end] - kept[range.start])
        .expect("BUG: a region keeps at most the glyphs it counts in u32")
}

/// Whether recording `glyph` under `scissor` would have left it out: the
/// cull of `batches/text.rs`.
pub(crate) fn outside_scissor(glyph: &impl GlyphQuad, scissor: ScissorRect) -> bool {
    glyph
        .device_box()
        .is_none_or(|(x, y, w, h)| crate::record::batches::outside_scissor(scissor, x, y, w, h))
}

/// Whether `scissor` holds every pixel of `extent`, so it culls no glyph
/// inside it.
fn holds(scissor: RootRect, extent: GridExtent) -> bool {
    // Whole pixels, exact in `f64`, as `outside_scissor` reads them.
    let [x, y, w, h] = extent.0.map(f64::from);
    scissor.holds(x, y, w, h)
}

/// Appends `items`, each through `place`; a copy of them where they are the
/// `same` here as in the recording.
#[inline]
fn extend_placed<T: Copy>(
    budget: &mut RecordingBudget,
    arena: &mut BudgetVec<T>,
    items: &[T],
    same: bool,
    place: impl Fn(T) -> T,
) {
    if same {
        arena.extend_from_slice(budget, items);
    } else {
        arena.extend(budget, items.iter().map(|&item| place(item)));
    }
}

/// [`extend_placed`] with the items that `kept`, counted as [`KeptGlyphCounts`] counts them, keeps.
#[inline]
fn extend_kept<T: Copy>(
    budget: &mut RecordingBudget,
    arena: &mut BudgetVec<T>,
    items: &[T],
    kept: Option<&[usize]>,
    same: bool,
    place: impl Fn(T) -> T,
) {
    let Some(kept) = kept else {
        extend_placed(budget, arena, items, same, place);
        return;
    };
    let kept = items.iter().zip(kept.windows(2));
    let kept = kept.filter(|(_, counts)| counts[1] > counts[0]);
    arena.extend(budget, kept.map(|(&item, _)| place(item)));
}

/// Appends the vertex indices `items`, whose vertices begin at `first`.
#[inline]
fn extend_offset(
    budget: &mut RecordingBudget,
    arena: &mut BudgetVec<u32>,
    items: &[u32],
    first: u32,
) {
    arena.extend(budget, items.iter().map(|&index| index + first));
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
            PlacedGlyphInstance::with_rgba(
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
