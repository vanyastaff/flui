//! Capturing a chunk's slice of a [`DrawSegment`] into an immutable
//! [`ChunkRecording`].

use super::tail::{Covering, Tail, relative};
use super::window::CaptureWindow;
use crate::pixel_space::RootRect;
use crate::record::clip_slot::ClipSlot;
use crate::record::command_ir::{
    CachedImageDraw, DrawRun, DrawSegment, GradientRun, ResidentMeshBatch, ResidentMeshDraw,
    ScissorRect, ScissorRegion, ShaderFill, TessellatedBatch, TexturedMeshVertex,
};
use crate::record::effects::GradientStop;
use crate::record::glyph_quad::{GlyphInstance, GlyphQuad, MappedQuad, UPRIGHT};
use crate::record::ink::PixelBox;
use crate::record::instancing::{
    ArcInstance, EllipticalRectInstance, LinearGradientInstance, PlacedGlyphInstance,
    RadialGradientInstance, RectInstance, ShadowInstance, SweepGradientInstance,
};
use crate::record::pixel_shift::{GridExtent, PixelOrigin, PixelShift, farthest};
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

/// One chunk's slice of a segment, every range relative to where it began.
#[derive(Debug)]
pub(crate) struct ChunkRecording {
    pub(super) rects: Vec<RectInstance>,
    pub(super) elliptical_rects: Vec<EllipticalRectInstance>,
    pub(super) arcs: Vec<ArcInstance>,
    pub(super) shadows: Vec<ShadowInstance>,
    pub(super) linear_gradients: Vec<LinearGradientInstance>,
    pub(super) radial_gradients: Vec<RadialGradientInstance>,
    pub(super) sweep_gradients: Vec<SweepGradientInstance>,
    pub(super) glyphs: Vec<GlyphInstance>,
    pub(super) placed_glyphs: Vec<PlacedGlyphInstance>,
    pub(super) stops: Vec<GradientStop>,
    pub(super) mesh_vertices: Vec<[f32; 2]>,
    pub(super) mesh_indices: Vec<u32>,
    pub(super) vertices: Vec<Vertex>,
    pub(super) indices: Vec<u32>,
    pub(super) tess_batches: Vec<TessellatedBatch>,
    /// The pixels the first batch may change, under no scissor, when it grew
    /// the batch before the chunk instead of starting its own, so no run of
    /// the chunk names it.
    pub(super) grown_batch: Option<PixelBox>,
    pub(super) resident_mesh_instances: Vec<ResidentMeshDraw>,
    pub(super) resident_mesh_batches: Vec<ResidentMeshBatch>,
    /// As `grown_batch`, of the first resident mesh batch.
    pub(super) grown_resident_batch: Option<PixelBox>,
    pub(super) glyph_scissors: Vec<ScissorRegion>,
    pub(super) placed_glyph_scissors: Vec<ScissorRegion>,
    pub(super) rect_scissors: Vec<ScissorRegion>,
    pub(super) elliptical_rect_scissors: Vec<ScissorRegion>,
    pub(super) arc_scissors: Vec<ScissorRegion>,
    pub(super) shadow_scissors: Vec<ScissorRegion>,
    pub(super) linear_gradient_runs: Vec<GradientRun>,
    pub(super) radial_gradient_runs: Vec<GradientRun>,
    pub(super) sweep_gradient_runs: Vec<GradientRun>,
    pub(super) cached_images: Vec<CachedImageDraw>,
    pub(super) shader_fills: Vec<ShaderFill>,
    pub(super) textured_mesh_vertices: Vec<TexturedMeshVertex>,
    pub(super) textured_mesh_indices: Vec<u32>,
    pub(super) runs: Vec<CapturedRun>,
    /// The SDF clip every instance and batch was recorded under.
    pub(super) clip: ClipSlot,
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
        const NEAR: f32 = (1_u32 << 20) as f32;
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
        let tiled = self.shader_fills.iter().filter_map(|fill| {
            let placed = fill.geometry.tiles()?;
            Some((placed.slot, placed.generation))
        });
        self.resident_mesh_batches
            .iter()
            .map(|batch| (batch.slot, batch.generation))
            .chain(tiled)
    }

    /// The gradient stops this recording splices into a segment's stop table.
    pub(crate) fn gradient_stop_count(&self) -> usize {
        self.stops.len()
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

/// Each of `items` through `rebase`, in a vector of exactly their number, as `Added::capture`
/// makes one. `None` when one does not rebase.
fn rebased<T, U>(items: &[T], rebase: impl Fn(&T) -> Option<U>) -> Option<Vec<U>> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(rebase(item)?);
    }
    Some(out)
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
        if let Some(mesh) = &mut run.mesh {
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
        let stops_mark = u32::try_from(mark.stops).ok()?;
        let vertex_mark = u32::try_from(mark.vertices).ok()?;
        let mesh_vertex_mark = u32::try_from(mark.mesh_vertices).ok()?;
        let mesh_index_mark = u32::try_from(mark.mesh_indices).ok()?;
        let textured_vertex_mark = u32::try_from(mark.textured_mesh_vertices).ok()?;
        let textured_index_mark = u32::try_from(mark.textured_mesh_indices).ok()?;

        let stops = current_gradient_stops.get(mark.stops..)?;
        let linear_gradients = rebased(
            linear_gradient_batch
                .instances
                .get(mark.linear_gradients..)?,
            |shape: &LinearGradientInstance| {
                Some(shape.with_stop_offset(shape.stop_offset.checked_sub(stops_mark)?))
            },
        )?;
        let radial_gradients = rebased(
            radial_gradient_batch
                .instances
                .get(mark.radial_gradients..)?,
            |shape: &RadialGradientInstance| {
                Some(shape.with_stop_offset(shape.stop_offset.checked_sub(stops_mark)?))
            },
        )?;
        let sweep_gradients = rebased(
            sweep_gradient_batch.instances.get(mark.sweep_gradients..)?,
            |shape: &SweepGradientInstance| {
                Some(shape.with_stop_offset(shape.stop_offset.checked_sub(stops_mark)?))
            },
        )?;
        let glyphs = glyph_batch.instances.get(mark.glyphs..)?.to_vec();
        let placed_glyphs = placed_glyph_batch.instances.get(mark.placed_glyphs..)?;
        // A glyph drawn in a gradient names a header its own chunk added.
        let placed_glyphs = if stops.is_empty() {
            placed_glyphs.to_vec()
        } else {
            rebased(placed_glyphs, |glyph: &PlacedGlyphInstance| {
                glyph.with_stops_from(stops_mark)
            })?
        };
        // So does a path.
        let mesh_draws = resident_mesh_instances.get(mark.resident_mesh_instances..)?;
        let mesh_draws = if stops.is_empty() {
            mesh_draws.to_vec()
        } else {
            rebased(mesh_draws, |draw: &ResidentMeshDraw| {
                draw.with_stops_from(stops_mark)
            })?
        };
        let mesh_indices = rebased(
            gradient_mesh_indices.get(mark.mesh_indices..)?,
            |index: &u32| index.checked_sub(mesh_vertex_mark),
        )?;
        let textured_indices = rebased(
            textured_mesh_indices.get(mark.textured_mesh_indices..)?,
            |index: &u32| index.checked_sub(textured_vertex_mark),
        )?;
        let fills = rebased(
            shader_fills.get(mark.shader_fills..)?,
            |fill: &ShaderFill| {
                Some(ShaderFill {
                    paint: (fill.paint).with_first_stop(|first| first.checked_sub(stops_mark))?,
                    geometry: (fill.geometry)
                        .rebased([mesh_index_mark, textured_index_mark], u32::checked_sub)?,
                    ..fill.clone()
                })
            },
        )?;
        let new_indices = rebased(indices.get(mark.indices..)?, |index: &u32| {
            index.checked_sub(vertex_mark)
        })?;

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

        // Ranges index the recording's own arenas. Its first tessellated
        // batch is the growth of the batch before the mark when that grew.
        let bases = ArenaBases {
            rects: mark.rects,
            elliptical_rects: mark.elliptical_rects,
            arcs: mark.arcs,
            shadows: mark.shadows,
            linear_gradients: mark.linear_gradients,
            radial_gradients: mark.radial_gradients,
            sweep_gradients: mark.sweep_gradients,
            tess_batches: mark.tess_batches.len - usize::from(grown_batch.is_some()),
            resident_mesh_batches: mark.resident_mesh_batches.len
                - usize::from(grown_resident_batch.is_some()),
            cached_images: mark.cached_images,
            external_images: mark.external_images,
            shader_fills: mark.shader_fills,
            glyphs: mark.glyphs,
            placed_glyphs: mark.placed_glyphs,
        };
        let captured_runs = mark.runs.added(runs)?.capture(|run, range| {
            let run = run.kind.with_range(range);
            Some(CapturedRun {
                ink: self.ink_under_no_scissor(&run),
                kind: run.with_range(relative(run.range(), bases.of(&run))?),
            })
        })?;

        let mut recording = ChunkRecording {
            rects: rect_batch.instances.get(mark.rects..)?.to_vec(),
            elliptical_rects: elliptical_rect_batch
                .instances
                .get(mark.elliptical_rects..)?
                .to_vec(),
            arcs: arc_batch.instances.get(mark.arcs..)?.to_vec(),
            shadows: shadow_batch.instances.get(mark.shadows..)?.to_vec(),
            linear_gradients,
            radial_gradients,
            sweep_gradients,
            glyphs,
            placed_glyphs,
            stops: stops.to_vec(),
            mesh_vertices: gradient_mesh_vertices.get(mark.mesh_vertices..)?.to_vec(),
            mesh_indices,
            vertices: vertices.get(mark.vertices..)?.to_vec(),
            indices: new_indices,
            tess_batches: batches,
            grown_batch,
            resident_mesh_instances: mesh_draws,
            resident_mesh_batches: mesh_batches,
            grown_resident_batch,
            glyph_scissors: capture_regions(glyph_scissors, mark.glyph_scissors, mark.glyphs)?,
            placed_glyph_scissors: capture_regions(
                placed_glyph_scissors,
                mark.placed_glyph_scissors,
                mark.placed_glyphs,
            )?,
            rect_scissors: capture_regions(rect_scissors, mark.rect_scissors, mark.rects)?,
            elliptical_rect_scissors: capture_regions(
                elliptical_rect_scissors,
                mark.elliptical_rect_scissors,
                mark.elliptical_rects,
            )?,
            arc_scissors: capture_regions(arc_scissors, mark.arc_scissors, mark.arcs)?,
            shadow_scissors: capture_regions(shadow_scissors, mark.shadow_scissors, mark.shadows)?,
            linear_gradient_runs: capture_gradient_runs(
                linear_gradient_runs,
                mark.linear_gradient_runs,
                mark.linear_gradients,
                mark.mesh_indices,
            )?,
            radial_gradient_runs: capture_gradient_runs(
                radial_gradient_runs,
                mark.radial_gradient_runs,
                mark.radial_gradients,
                mark.mesh_indices,
            )?,
            sweep_gradient_runs: capture_gradient_runs(
                sweep_gradient_runs,
                mark.sweep_gradient_runs,
                mark.sweep_gradients,
                mark.mesh_indices,
            )?,
            cached_images: cached_images.get(mark.cached_images..)?.to_vec(),
            shader_fills: fills,
            textured_mesh_vertices: textured_mesh_vertices
                .get(mark.textured_mesh_vertices..)?
                .to_vec(),
            textured_mesh_indices: textured_indices,
            runs: captured_runs,
            clip,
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
        shrink_to_fit(&mut recording);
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
        arcs,
        shadows,
        linear_gradients,
        radial_gradients,
        sweep_gradients,
        glyphs,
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
        glyph_scissors: _,
        placed_glyph_scissors: _,
        rect_scissors: _,
        elliptical_rect_scissors: _,
        arc_scissors: _,
        shadow_scissors: _,
        linear_gradient_runs: _,
        radial_gradient_runs: _,
        sweep_gradient_runs: _,
        cached_images,
        shader_fills,
        textured_mesh_vertices: _,
        textured_mesh_indices: _,
        runs: _,
        clip: _,
        cut: _,
        origin: _,
        window: _,
        farthest: _,
        glyph_placements: _,
        glyph_extent: _,
        bytes: _,
    } = recording;
    [
        farthest(rects.iter().copied()),
        farthest(elliptical_rects.iter().copied()),
        farthest(arcs.iter().copied()),
        farthest(shadows.iter().copied()),
        farthest(linear_gradients.iter().copied()),
        farthest(radial_gradients.iter().copied()),
        farthest(sweep_gradients.iter().copied()),
        farthest(glyphs.iter().copied()),
        farthest(placed_glyphs.iter().copied()),
        farthest(vertices.iter().copied()),
        farthest(resident_mesh_instances.iter().copied()),
        farthest(cached_images.iter().map(|draw| draw.instance)),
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
    let reaches = (recording.glyphs.iter().map(glyph_reach))
        .chain(recording.placed_glyphs.iter().map(glyph_reach));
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
    // By capacity, which `shrink_to_fit` brings to the length at capture.
    let ChunkRecording {
        rects,
        elliptical_rects,
        arcs,
        shadows,
        linear_gradients,
        radial_gradients,
        sweep_gradients,
        glyphs,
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
        shader_fills,
        textured_mesh_vertices,
        textured_mesh_indices,
        runs,
        clip: _,
        cut: _,
        origin: _,
        window: _,
        farthest: _,
        glyph_placements,
        glyph_extent: _,
        bytes: _,
    } = recording;
    std::mem::size_of::<ChunkRecording>()
        + held(rects)
        + held(elliptical_rects)
        + held(arcs)
        + held(shadows)
        + held(linear_gradients)
        + held(radial_gradients)
        + held(sweep_gradients)
        + held(glyphs)
        + held(placed_glyphs)
        + held(stops)
        + held(mesh_vertices)
        + held(mesh_indices)
        + held(vertices)
        + held(indices)
        + held(tess_batches)
        + held(resident_mesh_instances)
        + held(resident_mesh_batches)
        + held(glyph_scissors)
        + held(placed_glyph_scissors)
        + held(rect_scissors)
        + held(elliptical_rect_scissors)
        + held(arc_scissors)
        + held(shadow_scissors)
        + held(linear_gradient_runs)
        + held(radial_gradient_runs)
        + held(sweep_gradient_runs)
        + held(cached_images)
        + held(shader_fills)
        + (shader_fills.iter().map(ShaderFill::heap_bytes)).sum::<usize>()
        + held(textured_mesh_vertices)
        + held(textured_mesh_indices)
        + held(runs)
        + glyph_placements.heap_bytes()
}

/// The bytes `values` holds on the heap.
fn held<T>(values: &Vec<T>) -> usize {
    values.capacity().saturating_mul(std::mem::size_of::<T>())
}

/// Drops the spare capacity of every arena of `recording`.
fn shrink_to_fit(recording: &mut ChunkRecording) {
    let ChunkRecording {
        rects,
        elliptical_rects,
        arcs,
        shadows,
        linear_gradients,
        radial_gradients,
        sweep_gradients,
        glyphs,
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
        shader_fills,
        textured_mesh_vertices,
        textured_mesh_indices,
        runs,
        clip: _,
        cut: _,
        origin: _,
        window: _,
        farthest: _,
        glyph_placements: _,
        glyph_extent: _,
        bytes: _,
    } = recording;
    rects.shrink_to_fit();
    elliptical_rects.shrink_to_fit();
    arcs.shrink_to_fit();
    shadows.shrink_to_fit();
    linear_gradients.shrink_to_fit();
    radial_gradients.shrink_to_fit();
    sweep_gradients.shrink_to_fit();
    glyphs.shrink_to_fit();
    placed_glyphs.shrink_to_fit();
    stops.shrink_to_fit();
    mesh_vertices.shrink_to_fit();
    mesh_indices.shrink_to_fit();
    vertices.shrink_to_fit();
    indices.shrink_to_fit();
    tess_batches.shrink_to_fit();
    resident_mesh_instances.shrink_to_fit();
    resident_mesh_batches.shrink_to_fit();
    glyph_scissors.shrink_to_fit();
    placed_glyph_scissors.shrink_to_fit();
    rect_scissors.shrink_to_fit();
    elliptical_rect_scissors.shrink_to_fit();
    arc_scissors.shrink_to_fit();
    shadow_scissors.shrink_to_fit();
    linear_gradient_runs.shrink_to_fit();
    radial_gradient_runs.shrink_to_fit();
    sweep_gradient_runs.shrink_to_fit();
    cached_images.shrink_to_fit();
    shader_fills.shrink_to_fit();
    textured_mesh_vertices.shrink_to_fit();
    textured_mesh_indices.shrink_to_fit();
    runs.shrink_to_fit();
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
