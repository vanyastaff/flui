//! Capturing a chunk's slice of a [`DrawSegment`] into an immutable
//! [`ChunkRecording`].

use super::named_bases::{NamedBases, indices_from};
use super::tail::{Covering, Tail, relative};
use super::window::CaptureWindow;
use crate::pixel_space::RootRect;
use crate::record::clip_slot::ClipSlot;
use crate::record::command_ir::{
    CachedImageDraw, DrawRun, DrawSegment, GradientForm, GradientRun, ResidentMeshBatch,
    ResidentMeshDraw, ScissorRect, ScissorRegion, ShaderFill, TessellatedBatch, TexturedMeshVertex,
};
use crate::record::effects::GradientStop;
use crate::record::glyph_quad::{GlyphInstance, GlyphQuad, MappedQuad, UPRIGHT};
use crate::record::ink::PixelBox;
use crate::record::instancing::{
    ArcInstance, EllipticalRectInstance, LinearGradientInstance, PlacedGlyphInstance,
    RadialGradientInstance, RectInstance, ShadowInstance, SweepGradientInstance,
};
use crate::record::line_cache::LinePlace;
use crate::record::pixel_shift::{GridExtent, NEAR, PixelOrigin, PixelShift, farthest};
use crate::record::vertex::Vertex;
use crate::resources::generation::Generation;
use crate::resources::glyph_atlas::GlyphPlacements;
use crate::resources::recency::EntryId;
use crate::resources::texture_cache::TextureKey;

/// Where a chunk's recording began in a segment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SegmentMark {
    pub(crate) rects: usize,
    pub(crate) elliptical_rects: usize,
    pub(crate) arcs: usize,
    pub(crate) shadows: usize,
    pub(crate) linear_gradients: usize,
    pub(crate) radial_gradients: usize,
    pub(crate) sweep_gradients: usize,
    pub(crate) glyphs: usize,
    pub(crate) placed_glyphs: usize,
    pub(super) stops: usize,
    pub(super) mesh_vertices: usize,
    pub(super) mesh_indices: usize,
    pub(super) vertices: usize,
    pub(super) indices: usize,
    pub(super) tess_batches: Tail,
    pub(super) resident_mesh_instances: usize,
    pub(super) resident_mesh_batches: Tail,
    pub(super) glyph_scissors: Tail,
    pub(super) placed_glyph_scissors: Tail,
    pub(super) rect_scissors: Tail,
    pub(super) elliptical_rect_scissors: Tail,
    pub(super) arc_scissors: Tail,
    pub(super) shadow_scissors: Tail,
    pub(super) linear_gradient_runs: Tail,
    pub(super) radial_gradient_runs: Tail,
    pub(super) sweep_gradient_runs: Tail,
    pub(crate) cached_images: usize,
    pub(crate) external_images: usize,
    pub(crate) shader_fills: usize,
    pub(super) textured_mesh_vertices: usize,
    pub(super) textured_mesh_indices: usize,
    pub(super) runs: Tail,
}

impl SegmentMark {
    /// The bases a recording's runs are made relative to: its own arenas. Its first tessellated
    /// batch is the growth of the batch before the mark where that one grew (`grew`), and so is
    /// its first batch of resident meshes (`resident_grew`).
    fn arena_bases(&self, grew: bool, resident_grew: bool) -> ArenaBases {
        ArenaBases {
            rects: self.rects,
            elliptical_rects: self.elliptical_rects,
            arcs: self.arcs,
            shadows: self.shadows,
            linear_gradients: self.linear_gradients,
            radial_gradients: self.radial_gradients,
            sweep_gradients: self.sweep_gradients,
            tess_batches: self.tess_batches.len - usize::from(grew),
            resident_mesh_batches: self.resident_mesh_batches.len - usize::from(resident_grew),
            cached_images: self.cached_images,
            external_images: self.external_images,
            shader_fills: self.shader_fills,
            glyphs: self.glyphs,
            placed_glyphs: self.placed_glyphs,
        }
    }
}

/// Uncommon per-chunk draw arenas, allocated only when a cached chunk draws
/// gradients, arcs, analytic shadows, affine/gradient glyphs, tessellated paths,
/// resident meshes, or shader fills.
#[derive(Debug)]
pub(super) struct ColdChunkArenas {
    pub(super) arcs: Box<[ArcInstance]>,
    pub(super) shadows: Box<[ShadowInstance]>,
    pub(super) linear_gradients: Box<[LinearGradientInstance]>,
    pub(super) radial_gradients: Box<[RadialGradientInstance]>,
    pub(super) sweep_gradients: Box<[SweepGradientInstance]>,
    pub(super) placed_glyphs: Box<[PlacedGlyphInstance]>,
    pub(super) stops: Box<[GradientStop]>,
    pub(super) mesh_vertices: Box<[[f32; 2]]>,
    pub(super) mesh_indices: Box<[u32]>,
    pub(super) vertices: Box<[Vertex]>,
    pub(super) indices: Box<[u32]>,
    pub(super) tess_batches: Box<[TessellatedBatch]>,
    /// The pixels the first batch may change, under no scissor, when it grew
    /// the batch before the chunk instead of starting its own, so no run of
    /// the chunk names it.
    pub(super) grown_batch: Option<PixelBox>,
    pub(super) resident_mesh_instances: Box<[ResidentMeshDraw]>,
    pub(super) resident_mesh_batches: Box<[ResidentMeshBatch]>,
    /// As `grown_batch`, of the first resident mesh batch.
    pub(super) grown_resident_batch: Option<PixelBox>,
    pub(super) placed_glyph_scissors: Box<[ScissorRegion]>,
    pub(super) arc_scissors: Box<[ScissorRegion]>,
    pub(super) shadow_scissors: Box<[ScissorRegion]>,
    pub(super) linear_gradient_runs: Box<[GradientRun]>,
    pub(super) radial_gradient_runs: Box<[GradientRun]>,
    pub(super) sweep_gradient_runs: Box<[GradientRun]>,
    pub(super) shader_fills: Box<[ShaderFill]>,
    pub(super) textured_mesh_vertices: Box<[TexturedMeshVertex]>,
    pub(super) textured_mesh_indices: Box<[u32]>,
}

impl ColdChunkArenas {
    fn is_empty(&self) -> bool {
        self.arcs.is_empty()
            && self.shadows.is_empty()
            && self.linear_gradients.is_empty()
            && self.radial_gradients.is_empty()
            && self.sweep_gradients.is_empty()
            && self.placed_glyphs.is_empty()
            && self.stops.is_empty()
            && self.mesh_vertices.is_empty()
            && self.mesh_indices.is_empty()
            && self.vertices.is_empty()
            && self.indices.is_empty()
            && self.tess_batches.is_empty()
            && self.grown_batch.is_none()
            && self.resident_mesh_instances.is_empty()
            && self.resident_mesh_batches.is_empty()
            && self.grown_resident_batch.is_none()
            && self.placed_glyph_scissors.is_empty()
            && self.arc_scissors.is_empty()
            && self.shadow_scissors.is_empty()
            && self.linear_gradient_runs.is_empty()
            && self.radial_gradient_runs.is_empty()
            && self.sweep_gradient_runs.is_empty()
            && self.shader_fills.is_empty()
            && self.textured_mesh_vertices.is_empty()
            && self.textured_mesh_indices.is_empty()
    }
}

/// One chunk's slice of a segment, every range relative to where it began.
#[derive(Debug)]
pub(crate) struct ChunkRecording {
    pub(super) rects: Box<[RectInstance]>,
    pub(super) elliptical_rects: Box<[EllipticalRectInstance]>,
    pub(super) glyphs: Box<[GlyphInstance]>,
    pub(super) glyph_scissors: Box<[ScissorRegion]>,
    pub(super) rect_scissors: Box<[ScissorRegion]>,
    pub(super) elliptical_rect_scissors: Box<[ScissorRegion]>,
    pub(super) cached_images: Box<[CachedImageDraw]>,
    pub(super) runs: Box<[CapturedRun]>,
    pub(super) cold: Option<Box<ColdChunkArenas>>,
    /// Whether the chunk was recorded under a non-empty SDF clip (so captured
    /// instances carry a non-zero `clip_id` that an unclipped splice must clear).
    pub(super) had_clip: bool,
    /// Whether the clip the chunk was recorded under leaves parts of pixels, where a draw was
    /// recorded by that answer: a stroke takes a depth step where it does (ADR-0481 §1).
    pub(super) cut: Option<bool>,
    /// The whole device pixels the chunk was recorded at, which every device
    /// position it holds is relative to.
    pub(super) origin: PixelOrigin,
    /// The pixels outside of which glyphs of its text were left out, about the origin; `None` when
    /// none was.
    pub(super) window: Option<RootRect>,
    /// How far from the origin of the device the farthest position it holds
    /// lies along either axis, in pixels.
    pub(super) farthest: f32,
    /// The tiles the recording's glyphs lie on, each at its generation,
    /// which a splice checks and keeps in place (ADR-0511 §4).
    pub(super) glyph_placements: GlyphPlacements,
    /// What the glyphs it holds cover, which a splice
    /// tests against the entry scissor before it tests each glyph; `None`
    /// when it holds none.
    pub(super) glyph_extent: Option<GridExtent>,
    pub(super) bytes: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ChunkRecording>() <= 336);

/// A run of a recording.
#[derive(Clone, Debug)]
pub(super) struct CapturedRun {
    /// Its range indexes the recording's own arenas.
    pub(super) kind: DrawRun,
    /// The pixels it may change where it was recorded, under no scissor.
    pub(super) ink: PixelBox,
}

impl ChunkRecording {
    /// `ink`, the pixels some of the recording's draws may change where it was
    /// recorded, once `shift` moved the draws and `scissor` cuts them. `None`
    /// where the draws may land beside it: each position rounds once as it
    /// moves, by a 32nd of a pixel at most this near the origin of the device,
    /// and by whole pixels far from it, where a shape that starts there still
    /// ends inside a target.
    pub(super) fn ink_at(
        &self,
        ink: PixelBox,
        shift: Option<PixelShift>,
        scissor: ScissorRect,
    ) -> Option<PixelBox> {
        let moved = match shift {
            None => ink,
            Some(by) if self.farthest + by.longest() < NEAR => ink.shifted(by),
            Some(_) => return None,
        };
        Some(moved.within(scissor))
    }

    /// Whether the recording under `chain` would hold the same draws: none was recorded by how the
    /// clip cuts pixels, or `chain` cuts them alike.
    pub(crate) fn stands_under(&self, chain: &crate::record::clip_chain::ClipChain) -> bool {
        self.cut
            .is_none_or(|is_cut| is_cut == chain.has_antialias())
    }

    /// Whether the recording holds every glyph that can change `shown` with the chunk at `origin`: it
    /// was captured whole, or `shown` lies in the window it was captured in.
    pub(crate) fn shows(&self, shown: ScissorRect, origin: PixelOrigin) -> bool {
        let Some(window) = self.window else {
            return true;
        };
        let window = self.origin.carried(origin, window);
        shown.is_some_and(|shown| shown.is_empty() || window.intersection(shown) == shown)
    }

    /// The tiles the recording's glyphs lie on, each at its generation.
    pub(crate) fn glyph_placements(&self) -> &GlyphPlacements {
        &self.glyph_placements
    }

    /// The image of each draw the recording holds, at the generation of the
    /// texture its UV rectangle names.
    pub(crate) fn image_placements(&self) -> impl Iterator<Item = (&TextureKey, Generation)> {
        self.cached_images
            .iter()
            .map(|draw| (&draw.key, draw.generation))
    }

    /// The `(slot, generation)` of the geometry of each path the recording draws from the
    /// GPU, by a mesh or by tiles, checked against `PathCache` on splice (ADR-0466 §2).
    pub(crate) fn path_placements(
        &self,
    ) -> impl Iterator<Item = (EntryId, Generation)> + Clone + '_ {
        let shader_fills = self
            .cold
            .as_deref()
            .map_or(&[][..], |cold| &cold.shader_fills);
        let resident_mesh_batches = self
            .cold
            .as_deref()
            .map_or(&[][..], |cold| &cold.resident_mesh_batches);
        let tiled = shader_fills.iter().filter_map(|fill| {
            let placed = fill.geometry.tiles()?;
            Some((placed.slot, placed.generation))
        });
        resident_mesh_batches
            .iter()
            .map(|batch| (batch.slot, batch.generation))
            .chain(tiled)
    }

    /// Where the points of each line mesh the recording draws are, checked against `LineCache` on
    /// splice.
    pub(crate) fn line_placements(&self) -> impl Iterator<Item = LinePlace> + Clone + '_ {
        let shader_fills = self
            .cold
            .as_deref()
            .map_or(&[][..], |cold| &cold.shader_fills);
        shader_fills.iter().filter_map(|fill| fill.geometry.lines())
    }

    /// The gradient stops this recording splices into a segment's stop table.
    pub(crate) fn gradient_stop_count(&self) -> usize {
        self.cold.as_deref().map_or(0, |cold| cold.stops.len())
    }
}

/// Where each arena a run's range indexes begins: the segment's lengths at a
/// mark or at a splice, which a range is made relative to or rebased by.
#[derive(Clone, Copy)]
pub(crate) struct ArenaBases {
    pub(crate) rects: usize,
    pub(crate) elliptical_rects: usize,
    pub(crate) arcs: usize,
    pub(crate) shadows: usize,
    pub(crate) linear_gradients: usize,
    pub(crate) radial_gradients: usize,
    pub(crate) sweep_gradients: usize,
    pub(crate) tess_batches: usize,
    pub(crate) resident_mesh_batches: usize,
    pub(crate) cached_images: usize,
    pub(crate) external_images: usize,
    pub(crate) shader_fills: usize,
    pub(crate) glyphs: usize,
    pub(crate) placed_glyphs: usize,
}

impl ArenaBases {
    /// The base of the arena `run` indexes.
    pub(crate) fn of(&self, run: &DrawRun) -> usize {
        match run {
            DrawRun::Rect(_) => self.rects,
            DrawRun::EllipticalRect(_) => self.elliptical_rects,
            DrawRun::Arc(_) => self.arcs,
            DrawRun::Shadow(_) => self.shadows,
            DrawRun::LinearGradient(_) => self.linear_gradients,
            DrawRun::RadialGradient(_) => self.radial_gradients,
            DrawRun::SweepGradient(_) => self.sweep_gradients,
            DrawRun::Tess(_) => self.tess_batches,
            DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => self.resident_mesh_batches,
            DrawRun::CachedImage(_) => self.cached_images,
            DrawRun::ExternalImage(_) | DrawRun::ReadingImage(_) => self.external_images,
            DrawRun::ShaderFill(_) => self.shader_fills,
            DrawRun::Glyph(_) => self.glyphs,
            DrawRun::PlacedGlyph(_) | DrawRun::GradientGlyph(_) => self.placed_glyphs,
        }
    }
}

/// The scissor regions a chunk added, over instances counted from `base`, where the chunk's begin.
fn capture_regions(
    regions: &[ScissorRegion],
    tail: Tail,
    base: usize,
) -> Option<Vec<ScissorRegion>> {
    tail.added(regions)?
        .capture(|region, range| Some(region.over(relative(range, base)?)))
}

/// [`capture_regions`] for gradient runs, whose meshes are counted from `mesh_base` too.
fn capture_gradient_runs(
    runs: &[GradientRun],
    tail: Tail,
    base: usize,
    mesh_base: usize,
) -> Option<Vec<GradientRun>> {
    let mesh_base = u32::try_from(mesh_base).ok()?;
    tail.added(runs)?.capture(|run, range| {
        let mut run = run.over(relative(range, base)?);
        if let GradientForm::Mesh(mesh) = &mut run.form {
            *mesh = mesh.start.checked_sub(mesh_base)?..mesh.end.checked_sub(mesh_base)?;
        }
        Some(run)
    })
}

impl DrawSegment {
    /// Where a chunk recorded from now on begins.
    pub(crate) fn mark(&self) -> SegmentMark {
        // Every arena, so a new one fails to compile until it is mirrored
        // here, in `capture_since` and in `splice`.
        let Self {
            budget: _,
            rect_batch,
            elliptical_rect_batch,
            arc_batch,
            shadow_batch,
            linear_gradient_batch,
            radial_gradient_batch,
            sweep_gradient_batch,
            current_gradient_stops,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            vertices,
            indices,
            tess_batches,
            resident_mesh_instances,
            resident_mesh_batches,
            glyph_batch,
            placed_glyph_batch,
            glyph_scissors,
            placed_glyph_scissors,
            rect_scissors,
            elliptical_rect_scissors,
            arc_scissors,
            shadow_scissors,
            linear_gradient_runs,
            radial_gradient_runs,
            sweep_gradient_runs,
            cached_images,
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            has_edges: _,
            parted: _,
            shown_beneath: _,
            clip_table: _,
            runs,
            record_error: _,
        } = self;
        SegmentMark {
            rects: rect_batch.instances.len(),
            elliptical_rects: elliptical_rect_batch.instances.len(),
            arcs: arc_batch.instances.len(),
            shadows: shadow_batch.instances.len(),
            linear_gradients: linear_gradient_batch.instances.len(),
            radial_gradients: radial_gradient_batch.instances.len(),
            sweep_gradients: sweep_gradient_batch.instances.len(),
            glyphs: glyph_batch.instances.len(),
            placed_glyphs: placed_glyph_batch.instances.len(),
            stops: current_gradient_stops.len(),
            mesh_vertices: gradient_mesh_vertices.len(),
            mesh_indices: gradient_mesh_indices.len(),
            vertices: vertices.len(),
            indices: indices.len(),
            tess_batches: Tail::of(tess_batches),
            resident_mesh_instances: resident_mesh_instances.len(),
            resident_mesh_batches: Tail::of(resident_mesh_batches),
            glyph_scissors: Tail::of(glyph_scissors),
            placed_glyph_scissors: Tail::of(placed_glyph_scissors),
            rect_scissors: Tail::of(rect_scissors),
            elliptical_rect_scissors: Tail::of(elliptical_rect_scissors),
            arc_scissors: Tail::of(arc_scissors),
            shadow_scissors: Tail::of(shadow_scissors),
            linear_gradient_runs: Tail::of(linear_gradient_runs),
            radial_gradient_runs: Tail::of(radial_gradient_runs),
            sweep_gradient_runs: Tail::of(sweep_gradient_runs),
            cached_images: cached_images.len(),
            external_images: external_images.len(),
            shader_fills: shader_fills.len(),
            textured_mesh_vertices: textured_mesh_vertices.len(),
            textured_mesh_indices: textured_mesh_indices.len(),
            runs: Tail::of(runs),
        }
    }

    /// Takes back everything recorded since `mark`: each arena truncated to
    /// its length there, with the budget's charges for what it held given
    /// back, and the last element before the mark shrunk to the extent it had,
    /// which a later draw may have grown in place. Clip-table entries added
    /// since stay, unreferenced, until the segment is cleared.
    pub(crate) fn rewind(&mut self, mark: &SegmentMark) {
        // Every arena, so a new one fails to compile until it is rewound.
        let Self {
            budget,
            rect_batch,
            elliptical_rect_batch,
            arc_batch,
            shadow_batch,
            linear_gradient_batch,
            radial_gradient_batch,
            sweep_gradient_batch,
            current_gradient_stops,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            vertices,
            indices,
            tess_batches,
            resident_mesh_instances,
            resident_mesh_batches,
            glyph_batch,
            placed_glyph_batch,
            glyph_scissors,
            placed_glyph_scissors,
            rect_scissors,
            elliptical_rect_scissors,
            arc_scissors,
            shadow_scissors,
            linear_gradient_runs,
            radial_gradient_runs,
            sweep_gradient_runs,
            cached_images,
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            has_edges: _,
            parted,
            shown_beneath: _,
            clip_table: _,
            runs,
            record_error: _,
        } = self;
        rect_batch.instances.truncate(budget, mark.rects);
        elliptical_rect_batch
            .instances
            .truncate(budget, mark.elliptical_rects);
        arc_batch.instances.truncate(budget, mark.arcs);
        shadow_batch.instances.truncate(budget, mark.shadows);
        linear_gradient_batch
            .instances
            .truncate(budget, mark.linear_gradients);
        radial_gradient_batch
            .instances
            .truncate(budget, mark.radial_gradients);
        sweep_gradient_batch
            .instances
            .truncate(budget, mark.sweep_gradients);
        glyph_batch.instances.truncate(budget, mark.glyphs);
        placed_glyph_batch
            .instances
            .truncate(budget, mark.placed_glyphs);
        current_gradient_stops.truncate(budget, mark.stops);
        gradient_mesh_vertices.truncate(budget, mark.mesh_vertices);
        gradient_mesh_indices.truncate(budget, mark.mesh_indices);
        vertices.truncate(budget, mark.vertices);
        indices.truncate(budget, mark.indices);
        cached_images.truncate(budget, mark.cached_images);
        external_images.truncate(budget, mark.external_images);
        shader_fills.truncate(budget, mark.shader_fills);
        textured_mesh_vertices.truncate(budget, mark.textured_mesh_vertices);
        textured_mesh_indices.truncate(budget, mark.textured_mesh_indices);
        mark.tess_batches.restore(tess_batches, budget);
        resident_mesh_instances.truncate(budget, mark.resident_mesh_instances);
        mark.resident_mesh_batches
            .restore(resident_mesh_batches, budget);
        for (regions, tail) in [
            (glyph_scissors, mark.glyph_scissors),
            (placed_glyph_scissors, mark.placed_glyph_scissors),
            (rect_scissors, mark.rect_scissors),
            (elliptical_rect_scissors, mark.elliptical_rect_scissors),
            (arc_scissors, mark.arc_scissors),
            (shadow_scissors, mark.shadow_scissors),
        ] {
            tail.restore(regions, budget);
        }
        for (gradient_runs, tail) in [
            (linear_gradient_runs, mark.linear_gradient_runs),
            (radial_gradient_runs, mark.radial_gradient_runs),
            (sweep_gradient_runs, mark.sweep_gradient_runs),
        ] {
            tail.restore(gradient_runs, budget);
        }
        mark.runs.restore(runs, budget);
        parted.clear();
    }

    /// What was appended since `mark`, recorded under `clip` at `origin` and placing
    /// `glyph_placements`, with `cut` where a draw was recorded by how the clip cuts pixels
    /// ([`Self::stands_under`](ChunkRecording::stands_under)). `None` when it cannot be replayed
    /// alone: an arena below its mark (the segment was replaced) or an external image (its
    /// allocation is leased at recording).
    pub(crate) fn capture_since(
        &self,
        mark: &SegmentMark,
        clip: ClipSlot,
        cut: Option<bool>,
        origin: PixelOrigin,
        window: &CaptureWindow,
        glyph_placements: GlyphPlacements,
    ) -> Option<ChunkRecording> {
        let Self {
            budget: _,
            rect_batch,
            elliptical_rect_batch,
            arc_batch,
            shadow_batch,
            linear_gradient_batch,
            radial_gradient_batch,
            sweep_gradient_batch,
            current_gradient_stops,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            vertices,
            indices,
            tess_batches,
            resident_mesh_instances,
            resident_mesh_batches,
            glyph_batch,
            placed_glyph_batch,
            glyph_scissors,
            placed_glyph_scissors,
            rect_scissors,
            elliptical_rect_scissors,
            arc_scissors,
            shadow_scissors,
            linear_gradient_runs,
            radial_gradient_runs,
            sweep_gradient_runs,
            cached_images,
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            has_edges: _,
            parted: _,
            shown_beneath: _,
            clip_table: _,
            runs,
            record_error: _,
        } = self;
        if external_images.len() != mark.external_images {
            return None;
        }
        let named = NamedBases::of(mark)?;
        let stops = current_gradient_stops.get(mark.stops..)?;
        // A glyph or a path drawn in a gradient names a header its own chunk added, so a chunk
        // that added no stop has none to move.
        let placed_glyphs = placed_glyph_batch.instances.get(mark.placed_glyphs..)?;
        let mesh_draws = resident_mesh_instances.get(mark.resident_mesh_instances..)?;
        let (placed_glyphs, mesh_draws) = if stops.is_empty() {
            (placed_glyphs.to_vec(), mesh_draws.to_vec())
        } else {
            (
                named.stop_readers(placed_glyphs)?,
                named.stop_readers(mesh_draws)?,
            )
        };

        let batches = mark.tess_batches.added(tess_batches)?;
        let grown_batch = (batches.grown.as_ref())
            .map(|(batch, range)| self.ink_of_tess_batch(&batch.over(range.clone())));
        let batches =
            batches.capture(|batch, range| Some(batch.over(relative(range, mark.indices)?)))?;

        let mesh_batches = mark.resident_mesh_batches.added(resident_mesh_batches)?;
        let grown_resident_batch = (mesh_batches.grown.as_ref())
            .map(|(batch, range)| self.ink_of_resident_mesh_batch(&batch.over(range.clone())));
        let mesh_batches = mesh_batches.capture(|batch, range| {
            Some(batch.over(relative(range, mark.resident_mesh_instances)?))
        })?;

        let bases = mark.arena_bases(grown_batch.is_some(), grown_resident_batch.is_some());
        let captured_runs = mark.runs.added(runs)?.capture(|run, range| {
            let run = run.kind.with_range(range);
            Some(CapturedRun {
                ink: self.ink_under_no_scissor(&run),
                kind: run.with_range(relative(run.range(), bases.of(&run))?),
            })
        })?;

        let cold = ColdChunkArenas {
            arcs: arc_batch.instances.get(mark.arcs..)?.into(),
            shadows: shadow_batch.instances.get(mark.shadows..)?.into(),
            linear_gradients: named
                .stop_readers(
                    linear_gradient_batch
                        .instances
                        .get(mark.linear_gradients..)?,
                )?
                .into_boxed_slice(),
            radial_gradients: named
                .stop_readers(
                    radial_gradient_batch
                        .instances
                        .get(mark.radial_gradients..)?,
                )?
                .into_boxed_slice(),
            sweep_gradients: named
                .stop_readers(sweep_gradient_batch.instances.get(mark.sweep_gradients..)?)?
                .into_boxed_slice(),
            placed_glyphs: placed_glyphs.into_boxed_slice(),
            stops: stops.into(),
            mesh_vertices: gradient_mesh_vertices.get(mark.mesh_vertices..)?.into(),
            mesh_indices: indices_from(
                gradient_mesh_indices.get(mark.mesh_indices..)?,
                named.mesh_vertices,
            )?
            .into_boxed_slice(),
            vertices: vertices.get(mark.vertices..)?.into(),
            indices: indices_from(indices.get(mark.indices..)?, named.vertices)?.into_boxed_slice(),
            tess_batches: batches.into_boxed_slice(),
            grown_batch,
            resident_mesh_instances: mesh_draws.into_boxed_slice(),
            resident_mesh_batches: mesh_batches.into_boxed_slice(),
            grown_resident_batch,
            placed_glyph_scissors: capture_regions(
                placed_glyph_scissors,
                mark.placed_glyph_scissors,
                mark.placed_glyphs,
            )?
            .into_boxed_slice(),
            arc_scissors: capture_regions(arc_scissors, mark.arc_scissors, mark.arcs)?
                .into_boxed_slice(),
            shadow_scissors: capture_regions(shadow_scissors, mark.shadow_scissors, mark.shadows)?
                .into_boxed_slice(),
            linear_gradient_runs: capture_gradient_runs(
                linear_gradient_runs,
                mark.linear_gradient_runs,
                mark.linear_gradients,
                mark.mesh_indices,
            )?
            .into_boxed_slice(),
            radial_gradient_runs: capture_gradient_runs(
                radial_gradient_runs,
                mark.radial_gradient_runs,
                mark.radial_gradients,
                mark.mesh_indices,
            )?
            .into_boxed_slice(),
            sweep_gradient_runs: capture_gradient_runs(
                sweep_gradient_runs,
                mark.sweep_gradient_runs,
                mark.sweep_gradients,
                mark.mesh_indices,
            )?
            .into_boxed_slice(),
            shader_fills: named
                .shader_fills(shader_fills.get(mark.shader_fills..)?)?
                .into_boxed_slice(),
            textured_mesh_vertices: textured_mesh_vertices
                .get(mark.textured_mesh_vertices..)?
                .into(),
            textured_mesh_indices: indices_from(
                textured_mesh_indices.get(mark.textured_mesh_indices..)?,
                named.textured_vertices,
            )?
            .into_boxed_slice(),
        };

        let mut recording = ChunkRecording {
            rects: rect_batch.instances.get(mark.rects..)?.into(),
            elliptical_rects: elliptical_rect_batch
                .instances
                .get(mark.elliptical_rects..)?
                .into(),
            glyphs: glyph_batch.instances.get(mark.glyphs..)?.into(),
            glyph_scissors: capture_regions(glyph_scissors, mark.glyph_scissors, mark.glyphs)?
                .into_boxed_slice(),
            rect_scissors: capture_regions(rect_scissors, mark.rect_scissors, mark.rects)?
                .into_boxed_slice(),
            elliptical_rect_scissors: capture_regions(
                elliptical_rect_scissors,
                mark.elliptical_rect_scissors,
                mark.elliptical_rects,
            )?
            .into_boxed_slice(),
            cached_images: cached_images.get(mark.cached_images..)?.into(),
            runs: captured_runs.into_boxed_slice(),
            cold: (!cold.is_empty()).then(|| Box::new(cold)),
            had_clip: !clip.is_none(),
            cut,
            origin,
            window: window.limit(),
            farthest: 0.0,
            glyph_placements,
            glyph_extent: None,
            bytes: 0,
        };
        recording.glyph_extent = grid_extent(&recording);
        recording.farthest = farthest_position(&recording);
        recording.bytes = recording_bytes(&recording);
        Some(recording)
    }
}

/// The whole pixels `(left, top, right, bottom)` no splice moves `glyph` past, or `None` where the
/// mapped corners are not finite or fall outside the integers `f32` holds, so that a splice asks
/// each glyph.
fn glyph_reach(glyph: &impl GlyphQuad) -> Option<(i64, i64, i64, i64)> {
    const MAX_EXACT_COORD: i64 = 1 << 23;
    const MAX_EXACT_ORIGIN: f32 = (1_u32 << 22) as f32;
    let MappedQuad { linear, origin, .. } = glyph.quad();
    let on_grid = linear == UPRIGHT && origin == [0.0; 2];
    if !on_grid && !(origin.iter()).all(|along| along.is_finite() && along.abs() < MAX_EXACT_ORIGIN)
    {
        return None;
    }
    let (x, y, w, h) = glyph.device_box()?;
    let right = x.checked_add(w)?;
    let bottom = y.checked_add(h)?;
    // Pad affine glyphs by 1 px so 0.5-ulp `f32` rounding of `origin + shift`
    // on splice can never push a glyph past the cached extent.
    let pad = i64::from(!on_grid);
    let (left, top, right, bottom) = (
        x.checked_sub(pad)?,
        y.checked_sub(pad)?,
        right.checked_add(pad)?,
        bottom.checked_add(pad)?,
    );
    let in_range = |v: i64| (-MAX_EXACT_COORD..=MAX_EXACT_COORD).contains(&v);
    (in_range(left) && in_range(top) && in_range(right) && in_range(bottom))
        .then_some((left, top, right, bottom))
}

/// How far the farthest device position of `recording` lies from the origin of
/// the device along either axis, in pixels.
fn farthest_position(recording: &ChunkRecording) -> f32 {
    let ChunkRecording {
        rects,
        elliptical_rects,
        glyphs,
        glyph_scissors: _,
        rect_scissors: _,
        elliptical_rect_scissors: _,
        cached_images,
        runs: _,
        cold,
        had_clip: _,
        cut: _,
        origin: _,
        window: _,
        farthest: _,
        glyph_placements: _,
        glyph_extent: _,
        bytes: _,
    } = recording;
    let common = [
        farthest(rects.iter().copied()),
        farthest(elliptical_rects.iter().copied()),
        farthest(glyphs.iter().copied()),
        farthest(cached_images.iter().map(|draw| draw.instance)),
    ]
    .into_iter()
    .fold(0.0, f32::max);
    let Some(cold) = cold.as_deref() else {
        return common;
    };
    let ColdChunkArenas {
        arcs,
        shadows,
        linear_gradients,
        radial_gradients,
        sweep_gradients,
        placed_glyphs,
        stops: _,
        mesh_vertices: _,
        mesh_indices: _,
        vertices,
        indices: _,
        tess_batches: _,
        grown_batch: _,
        resident_mesh_instances,
        resident_mesh_batches: _,
        grown_resident_batch: _,
        placed_glyph_scissors: _,
        arc_scissors: _,
        shadow_scissors: _,
        linear_gradient_runs: _,
        radial_gradient_runs: _,
        sweep_gradient_runs: _,
        shader_fills,
        textured_mesh_vertices: _,
        textured_mesh_indices: _,
    } = cold;
    [
        common,
        farthest(arcs.iter().copied()),
        farthest(shadows.iter().copied()),
        farthest(linear_gradients.iter().copied()),
        farthest(radial_gradients.iter().copied()),
        farthest(sweep_gradients.iter().copied()),
        farthest(placed_glyphs.iter().copied()),
        farthest(vertices.iter().copied()),
        farthest(resident_mesh_instances.iter().copied()),
        farthest(shader_fills.iter().map(|fill| fill.translate)),
    ]
    .into_iter()
    .fold(0.0, f32::max)
}

/// What all glyphs of `recording` cover; `None` when it has none or when any glyph's
/// bounds cannot be represented exactly in `GridExtent` (forcing per-glyph
/// culling on splice).
fn grid_extent(recording: &ChunkRecording) -> Option<GridExtent> {
    const MAX_EXACT_SPAN: i64 = 1 << 24;
    let mut extent: Option<(i64, i64, i64, i64)> = None;
    let placed_glyphs = recording
        .cold
        .as_deref()
        .map_or(&[][..], |cold| &cold.placed_glyphs);
    let reaches =
        (recording.glyphs.iter().map(glyph_reach)).chain(placed_glyphs.iter().map(glyph_reach));
    for reach in reaches {
        let (x, y, r, b) = reach?;
        extent = Some(match extent {
            None => (x, y, r, b),
            Some((left, top, right, bottom)) => {
                (left.min(x), top.min(y), right.max(r), bottom.max(b))
            }
        });
    }
    let (left, top, right, bottom) = extent?;
    let w = right.checked_sub(left)?;
    let h = bottom.checked_sub(top)?;
    (w <= MAX_EXACT_SPAN && h <= MAX_EXACT_SPAN).then_some(GridExtent([
        left as f32,
        top as f32,
        w as f32,
        h as f32,
    ]))
}

/// What a recording holds, in bytes, for the cache's budget.
fn recording_bytes(recording: &ChunkRecording) -> usize {
    let ChunkRecording {
        rects,
        elliptical_rects,
        glyphs,
        glyph_scissors,
        rect_scissors,
        elliptical_rect_scissors,
        cached_images,
        runs,
        cold,
        had_clip: _,
        cut: _,
        origin: _,
        window: _,
        farthest: _,
        glyph_placements,
        glyph_extent: _,
        bytes: _,
    } = recording;
    let cold_bytes = cold.as_deref().map_or(0, |cold| {
        let ColdChunkArenas {
            arcs,
            shadows,
            linear_gradients,
            radial_gradients,
            sweep_gradients,
            placed_glyphs,
            stops,
            mesh_vertices,
            mesh_indices,
            vertices,
            indices,
            tess_batches,
            grown_batch: _,
            resident_mesh_instances,
            resident_mesh_batches,
            grown_resident_batch: _,
            placed_glyph_scissors,
            arc_scissors,
            shadow_scissors,
            linear_gradient_runs,
            radial_gradient_runs,
            sweep_gradient_runs,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
        } = cold;
        std::mem::size_of::<ColdChunkArenas>()
            + held(arcs)
            + held(shadows)
            + held(linear_gradients)
            + held(radial_gradients)
            + held(sweep_gradients)
            + held(placed_glyphs)
            + held(stops)
            + held(mesh_vertices)
            + held(mesh_indices)
            + held(vertices)
            + held(indices)
            + held(tess_batches)
            + held(resident_mesh_instances)
            + held(resident_mesh_batches)
            + held(placed_glyph_scissors)
            + held(arc_scissors)
            + held(shadow_scissors)
            + held(linear_gradient_runs)
            + held(radial_gradient_runs)
            + held(sweep_gradient_runs)
            + held(shader_fills)
            + (shader_fills.iter().map(ShaderFill::heap_bytes)).sum::<usize>()
            + held(textured_mesh_vertices)
            + held(textured_mesh_indices)
    });
    std::mem::size_of::<ChunkRecording>()
        + held(rects)
        + held(elliptical_rects)
        + held(glyphs)
        + held(glyph_scissors)
        + held(rect_scissors)
        + held(elliptical_rect_scissors)
        + held(cached_images)
        + held(runs)
        + cold_bytes
        + glyph_placements.heap_bytes()
}

/// The bytes `values` holds on the heap.
fn held<T>(values: &[T]) -> usize {
    std::mem::size_of_val(values)
}

#[cfg(test)]
impl DrawSegment {
    /// The segment's IR as bytes, for a test that compares two recordings:
    /// the instance arenas as they are uploaded, the other elements by value,
    /// clip chains by their links' values.
    pub(crate) fn ir_bytes(&self, out: &mut Vec<u8>) {
        let Self {
            budget: _,
            rect_batch,
            elliptical_rect_batch,
            arc_batch,
            shadow_batch,
            linear_gradient_batch,
            radial_gradient_batch,
            sweep_gradient_batch,
            current_gradient_stops,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            vertices,
            indices,
            tess_batches,
            resident_mesh_instances,
            resident_mesh_batches,
            glyph_batch,
            placed_glyph_batch,
            glyph_scissors,
            placed_glyph_scissors,
            rect_scissors,
            elliptical_rect_scissors,
            arc_scissors,
            shadow_scissors,
            linear_gradient_runs,
            radial_gradient_runs,
            sweep_gradient_runs,
            cached_images,
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            has_edges: _,
            parted: _,
            shown_beneath: _,
            clip_table,
            runs,
            record_error,
        } = self;
        out.extend_from_slice(clip_table.as_bytes());
        for bytes in [
            bytemuck::cast_slice::<RectInstance, u8>(&rect_batch.instances),
            bytemuck::cast_slice(&elliptical_rect_batch.instances),
            bytemuck::cast_slice(&arc_batch.instances),
            bytemuck::cast_slice(&shadow_batch.instances),
            bytemuck::cast_slice(&linear_gradient_batch.instances),
            bytemuck::cast_slice(&radial_gradient_batch.instances),
            bytemuck::cast_slice(&sweep_gradient_batch.instances),
            bytemuck::cast_slice(&glyph_batch.instances),
            bytemuck::cast_slice(&placed_glyph_batch.instances),
            bytemuck::cast_slice(current_gradient_stops),
            bytemuck::cast_slice(gradient_mesh_vertices),
            bytemuck::cast_slice(gradient_mesh_indices),
            bytemuck::cast_slice(vertices),
            bytemuck::cast_slice(indices),
            bytemuck::cast_slice(resident_mesh_instances),
            bytemuck::cast_slice(textured_mesh_vertices),
            bytemuck::cast_slice(textured_mesh_indices),
        ] {
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        // By their elements: what a recording charged its budget follows
        // the arenas' growth, which is not the IR.
        let text = format!(
            "{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{}{record_error:?}",
            &tess_batches[..],
            &resident_mesh_batches[..],
            &glyph_scissors[..],
            &placed_glyph_scissors[..],
            &rect_scissors[..],
            &elliptical_rect_scissors[..],
            &arc_scissors[..],
            &shadow_scissors[..],
            &linear_gradient_runs[..],
            &radial_gradient_runs[..],
            &sweep_gradient_runs[..],
            &cached_images[..],
            &shader_fills[..],
            external_images.len(),
        );
        out.extend_from_slice(text.as_bytes());
        for run in runs {
            out.extend_from_slice(format!("{:?}{}", run.kind, run.clip.describe()).as_bytes());
        }
    }
}
