//! Capturing a chunk's slice of a [`DrawSegment`] into an immutable
//! [`ChunkRecording`].

use crate::record::clip_slot::ClipSlot;
use crate::record::command_ir::{
    CachedImageDraw, DrawRun, DrawSegment, GradientRun, RecordedRun, ResidentMeshBatch,
    ResidentMeshDraw, ScissorRect, ScissorRegion, ShaderFill, TessellatedBatch, TexturedMeshVertex,
};
use crate::record::effects::GradientStop;
use crate::record::ink::PixelBox;
use crate::record::instancing::{
    ArcInstance, CircleInstance, EllipticalRectInstance, GlyphInstance, LinearGradientInstance,
    RadialGradientInstance, RectInstance, ShadowInstance, SweepGradientInstance,
};
use crate::record::pixel_shift::{GridExtent, PixelOrigin, PixelShift, farthest};
use crate::record::vertex::Vertex;
use crate::resources::generation::Generation;
use crate::resources::glyph_atlas::GlyphPlacements;
use crate::resources::recency::EntryId;
use crate::resources::texture_cache::TextureKey;

/// An arena's length where a chunk began, and the extent of its last
/// element, which the chunk's first draw may have grown in place: a region's
/// or gradient run's instance count, a run's range end, a tessellated
/// batch's index count.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tail {
    pub(super) len: usize,
    pub(super) extent: Option<usize>,
}

/// Where a chunk's recording began in a segment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SegmentMark {
    pub(super) rects: usize,
    pub(super) elliptical_rects: usize,
    pub(super) circles: usize,
    pub(super) arcs: usize,
    pub(super) shadows: usize,
    pub(super) linear_gradients: usize,
    pub(super) radial_gradients: usize,
    pub(super) sweep_gradients: usize,
    pub(super) glyphs: usize,
    pub(super) stops: usize,
    pub(super) mesh_vertices: usize,
    pub(super) mesh_indices: usize,
    pub(super) vertices: usize,
    pub(super) indices: usize,
    pub(super) tess_batches: Tail,
    pub(super) resident_mesh_instances: usize,
    pub(super) resident_mesh_batches: Tail,
    pub(super) glyph_scissors: Tail,
    pub(super) rect_scissors: Tail,
    pub(super) elliptical_rect_scissors: Tail,
    pub(super) circle_scissors: Tail,
    pub(super) arc_scissors: Tail,
    pub(super) shadow_scissors: Tail,
    pub(super) linear_gradient_runs: Tail,
    pub(super) radial_gradient_runs: Tail,
    pub(super) sweep_gradient_runs: Tail,
    pub(super) cached_images: usize,
    pub(super) external_images: usize,
    pub(super) shader_fills: usize,
    pub(super) textured_mesh_vertices: usize,
    pub(super) textured_mesh_indices: usize,
    pub(super) runs: Tail,
}

/// One chunk's slice of a segment, every range relative to where it began.
#[derive(Debug)]
pub(crate) struct ChunkRecording {
    pub(super) rects: Vec<RectInstance>,
    pub(super) elliptical_rects: Vec<EllipticalRectInstance>,
    pub(super) circles: Vec<CircleInstance>,
    pub(super) arcs: Vec<ArcInstance>,
    pub(super) shadows: Vec<ShadowInstance>,
    pub(super) linear_gradients: Vec<LinearGradientInstance>,
    pub(super) radial_gradients: Vec<RadialGradientInstance>,
    pub(super) sweep_gradients: Vec<SweepGradientInstance>,
    pub(super) glyphs: Vec<GlyphInstance>,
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
    pub(super) rect_scissors: Vec<ScissorRegion>,
    pub(super) elliptical_rect_scissors: Vec<ScissorRegion>,
    pub(super) circle_scissors: Vec<ScissorRegion>,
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
    /// How far from the origin of the device the farthest position it holds
    /// lies along either axis, in pixels.
    pub(super) farthest: f32,
    /// The tiles the recording's glyphs lie on, each at its generation,
    /// which a splice checks and keeps in place (ADR-0511 §4).
    pub(super) glyph_placements: GlyphPlacements,
    /// What the glyphs it holds on the device grid cover, which a splice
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

    /// The `(slot, generation)` of each GPU-resident path mesh the recording
    /// references, checked against `PathCache` on splice (ADR-0466 §2).
    pub(crate) fn resident_mesh_placements(
        &self,
    ) -> impl Iterator<Item = (EntryId, Generation)> + Clone + '_ {
        self.resident_mesh_batches
            .iter()
            .map(|batch| (batch.slot, batch.generation))
    }

    /// The gradient stops this recording splices into a segment's stop table.
    pub(crate) fn gradient_stop_count(&self) -> usize {
        self.stops.len()
    }
}

/// Where each arena a run's range indexes begins: the segment's lengths at a
/// mark or at a splice, which a range is made relative to or rebased by.
#[derive(Clone, Copy)]
pub(super) struct ArenaBases {
    pub(super) rects: usize,
    pub(super) elliptical_rects: usize,
    pub(super) circles: usize,
    pub(super) arcs: usize,
    pub(super) shadows: usize,
    pub(super) linear_gradients: usize,
    pub(super) radial_gradients: usize,
    pub(super) sweep_gradients: usize,
    pub(super) tess_batches: usize,
    pub(super) resident_mesh_batches: usize,
    pub(super) cached_images: usize,
    pub(super) external_images: usize,
    pub(super) shader_fills: usize,
    pub(super) glyphs: usize,
}

impl ArenaBases {
    /// The base of the arena `run` indexes.
    pub(super) fn of(&self, run: &DrawRun) -> usize {
        match run {
            DrawRun::Rect(_) => self.rects,
            DrawRun::EllipticalRect(_) => self.elliptical_rects,
            DrawRun::Circle(_) => self.circles,
            DrawRun::Arc(_) => self.arcs,
            DrawRun::Shadow(_) => self.shadows,
            DrawRun::LinearGradient(_) => self.linear_gradients,
            DrawRun::RadialGradient(_) => self.radial_gradients,
            DrawRun::SweepGradient(_) => self.sweep_gradients,
            DrawRun::Tess(_) => self.tess_batches,
            DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => self.resident_mesh_batches,
            DrawRun::CachedImage(_) => self.cached_images,
            DrawRun::ExternalImage(_) => self.external_images,
            DrawRun::ShaderFill(_) => self.shader_fills,
            DrawRun::Glyph(_) | DrawRun::GradientGlyph(_) => self.glyphs,
        }
    }
}

/// `range` moved down by `base`; `None` when it reaches below it.
fn relative(range: std::ops::Range<usize>, base: usize) -> Option<std::ops::Range<usize>> {
    Some(range.start.checked_sub(base)?..range.end.checked_sub(base)?)
}

/// Each of `items` through `rebase`, after `first` when there is one, in a
/// vector of exactly their number: a recording holds no spare room, and an
/// arena the chunk left alone allocates nothing. `None` when one does not
/// rebase.
fn rebased<T, U>(
    first: Option<U>,
    items: &[T],
    rebase: impl Fn(&T) -> Option<U>,
) -> Option<Vec<U>> {
    let mut out = Vec::with_capacity(items.len() + usize::from(first.is_some()));
    out.extend(first);
    for item in items {
        out.push(rebase(item)?);
    }
    Some(out)
}

/// What the chunk's first draw did to the last element before the mark.
#[derive(Clone, Copy)]
enum Growth {
    /// Left it as it was, or there was none.
    None,
    /// Added `count` elements to it, the first at `start`.
    Grew { start: u32, count: u32 },
}

/// What the chunk did to `last`, the start and count of the last element
/// before the mark, which held `extent` there; `None` when it shrank or the
/// sum overflows.
fn growth(last: Option<(u32, u32)>, extent: Option<usize>) -> Option<Growth> {
    let (Some((start, count)), Some(extent)) = (last, extent) else {
        return Some(Growth::None);
    };
    let extent = u32::try_from(extent).ok()?;
    let grown = count.checked_sub(extent)?;
    if grown == 0 {
        return Some(Growth::None);
    }
    Some(Growth::Grew {
        start: start.checked_add(extent)?,
        count: grown,
    })
}

/// A region tail's elements from the mark on, the growth of the element
/// before it first, each `start` relative to the instance arena's `mark`.
fn capture_regions(
    regions: &[ScissorRegion],
    tail: Tail,
    mark: usize,
) -> Option<Vec<ScissorRegion>> {
    let mark = u32::try_from(mark).ok()?;
    let fresh = regions.get(tail.len..)?;
    let last = match tail.len.checked_sub(1) {
        Some(last) => Some(regions.get(last)?),
        None => None,
    };
    let grown = match growth(last.map(|last| (last.start, last.count)), tail.extent)? {
        Growth::Grew { start, count } => Some(ScissorRegion {
            scissor: last?.scissor,
            start: start.checked_sub(mark)?,
            count,
        }),
        Growth::None => None,
    };
    rebased(grown, fresh, |region| {
        Some(ScissorRegion {
            scissor: region.scissor,
            start: region.start.checked_sub(mark)?,
            count: region.count,
        })
    })
}

/// [`capture_regions`] for gradient runs, whose mesh ranges are relative to
/// the mesh index arena's `mesh_mark` too.
fn capture_gradient_runs(
    runs: &[GradientRun],
    tail: Tail,
    mark: usize,
    mesh_mark: usize,
) -> Option<Vec<GradientRun>> {
    let mark = u32::try_from(mark).ok()?;
    let mesh_mark = u32::try_from(mesh_mark).ok()?;
    let fresh = runs.get(tail.len..)?;
    let last = match tail.len.checked_sub(1) {
        Some(last) => Some(runs.get(last)?),
        None => None,
    };
    let grown = match growth(last.map(|last| (last.start, last.count)), tail.extent)? {
        Growth::Grew { start, count } => {
            let last = last?;
            Some(GradientRun {
                scissor: last.scissor,
                blend: last.blend,
                start: start.checked_sub(mark)?,
                count,
                mesh: None,
                single_coverage: crate::device::samples::SingleCoverage::NotNeeded,
            })
        }
        Growth::None => None,
    };
    rebased(grown, fresh, |run| {
        let mesh = match &run.mesh {
            Some(mesh) => {
                Some(mesh.start.checked_sub(mesh_mark)?..mesh.end.checked_sub(mesh_mark)?)
            }
            None => None,
        };
        Some(GradientRun {
            scissor: run.scissor,
            blend: run.blend,
            start: run.start.checked_sub(mark)?,
            count: run.count,
            mesh,
            single_coverage: run.single_coverage,
        })
    })
}

fn region_tail(regions: &[ScissorRegion]) -> Tail {
    Tail {
        len: regions.len(),
        extent: regions.last().map(|region| region.count as usize),
    }
}

fn gradient_tail(runs: &[GradientRun]) -> Tail {
    Tail {
        len: runs.len(),
        extent: runs.last().map(|run| run.count as usize),
    }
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
            circle_batch,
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
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            attachment_to_root: _,
            clip_table: _,
            runs,
            record_error: _,
        } = self;
        SegmentMark {
            rects: rect_batch.instances.len(),
            elliptical_rects: elliptical_rect_batch.instances.len(),
            circles: circle_batch.instances.len(),
            arcs: arc_batch.instances.len(),
            shadows: shadow_batch.instances.len(),
            linear_gradients: linear_gradient_batch.instances.len(),
            radial_gradients: radial_gradient_batch.instances.len(),
            sweep_gradients: sweep_gradient_batch.instances.len(),
            glyphs: glyph_batch.instances.len(),
            stops: current_gradient_stops.len(),
            mesh_vertices: gradient_mesh_vertices.len(),
            mesh_indices: gradient_mesh_indices.len(),
            vertices: vertices.len(),
            indices: indices.len(),
            tess_batches: Tail {
                len: tess_batches.len(),
                extent: tess_batches.last().map(|batch| batch.index_count as usize),
            },
            resident_mesh_instances: resident_mesh_instances.len(),
            resident_mesh_batches: Tail {
                len: resident_mesh_batches.len(),
                extent: resident_mesh_batches
                    .last()
                    .map(|batch| batch.instance_count as usize),
            },
            glyph_scissors: region_tail(glyph_scissors),
            rect_scissors: region_tail(rect_scissors),
            elliptical_rect_scissors: region_tail(elliptical_rect_scissors),
            circle_scissors: region_tail(circle_scissors),
            arc_scissors: region_tail(arc_scissors),
            shadow_scissors: region_tail(shadow_scissors),
            linear_gradient_runs: gradient_tail(linear_gradient_runs),
            radial_gradient_runs: gradient_tail(radial_gradient_runs),
            sweep_gradient_runs: gradient_tail(sweep_gradient_runs),
            cached_images: cached_images.len(),
            external_images: external_images.len(),
            shader_fills: shader_fills.len(),
            textured_mesh_vertices: textured_mesh_vertices.len(),
            textured_mesh_indices: textured_mesh_indices.len(),
            runs: Tail {
                len: runs.len(),
                extent: runs.last().map(|run| run.kind.range().end),
            },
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
            circle_batch,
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
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            attachment_to_root: _,
            clip_table: _,
            runs,
            record_error: _,
        } = self;
        rect_batch.instances.truncate(budget, mark.rects);
        elliptical_rect_batch
            .instances
            .truncate(budget, mark.elliptical_rects);
        circle_batch.instances.truncate(budget, mark.circles);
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
        tess_batches.truncate(budget, mark.tess_batches.len);
        if let (Some(extent), Some(last)) = (mark.tess_batches.extent, tess_batches.last_mut()) {
            last.index_count = u32::try_from(extent).expect("BUG: a batch's count was a u32");
        }
        resident_mesh_instances.truncate(budget, mark.resident_mesh_instances);
        resident_mesh_batches.truncate(budget, mark.resident_mesh_batches.len);
        if let (Some(extent), Some(last)) = (
            mark.resident_mesh_batches.extent,
            resident_mesh_batches.last_mut(),
        ) {
            last.instance_count = u32::try_from(extent).expect("BUG: a batch's count was a u32");
        }
        for (regions, tail) in [
            (glyph_scissors, mark.glyph_scissors),
            (rect_scissors, mark.rect_scissors),
            (elliptical_rect_scissors, mark.elliptical_rect_scissors),
            (circle_scissors, mark.circle_scissors),
            (arc_scissors, mark.arc_scissors),
            (shadow_scissors, mark.shadow_scissors),
        ] {
            regions.truncate(budget, tail.len);
            if let (Some(extent), Some(last)) = (tail.extent, regions.last_mut()) {
                last.count = u32::try_from(extent).expect("BUG: a region's count was a u32");
            }
        }
        for (gradient_runs, tail) in [
            (linear_gradient_runs, mark.linear_gradient_runs),
            (radial_gradient_runs, mark.radial_gradient_runs),
            (sweep_gradient_runs, mark.sweep_gradient_runs),
        ] {
            gradient_runs.truncate(budget, tail.len);
            if let (Some(extent), Some(last)) = (tail.extent, gradient_runs.last_mut()) {
                last.count = u32::try_from(extent).expect("BUG: a run's count was a u32");
            }
        }
        runs.truncate(budget, mark.runs.len);
        if let (Some(end), Some(last)) = (mark.runs.extent, runs.last_mut()) {
            let start = last.kind.range().start;
            last.kind = last.kind.with_range(start..end);
        }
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
        glyph_placements: GlyphPlacements,
    ) -> Option<ChunkRecording> {
        let Self {
            budget: _,
            rect_batch,
            elliptical_rect_batch,
            circle_batch,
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
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            attachment_to_root: _,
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
        let index_mark = u32::try_from(mark.indices).ok()?;
        let resident_instance_mark = u32::try_from(mark.resident_mesh_instances).ok()?;

        let linear_gradients = rebased(
            None,
            linear_gradient_batch
                .instances
                .get(mark.linear_gradients..)?,
            |&instance: &LinearGradientInstance| {
                let mut instance = instance;
                instance.stop_offset = instance.stop_offset.checked_sub(stops_mark)?;
                Some(instance)
            },
        )?;
        let radial_gradients = rebased(
            None,
            radial_gradient_batch
                .instances
                .get(mark.radial_gradients..)?,
            |&instance: &RadialGradientInstance| {
                let mut instance = instance;
                instance.stop_offset = instance.stop_offset.checked_sub(stops_mark)?;
                Some(instance)
            },
        )?;
        let sweep_gradients = rebased(
            None,
            sweep_gradient_batch.instances.get(mark.sweep_gradients..)?,
            |&instance: &SweepGradientInstance| {
                let mut instance = instance;
                instance.stop_offset = instance.stop_offset.checked_sub(stops_mark)?;
                Some(instance)
            },
        )?;
        let stops = current_gradient_stops.get(mark.stops..)?;
        let glyphs = glyph_batch.instances.get(mark.glyphs..)?;
        // A glyph drawn in a gradient names a header its own chunk added.
        let glyphs = if stops.is_empty() {
            glyphs.to_vec()
        } else {
            rebased(None, glyphs, |glyph: &GlyphInstance| {
                glyph.with_stops_from(stops_mark)
            })?
        };
        // So does a path.
        let mesh_draws = resident_mesh_instances.get(mark.resident_mesh_instances..)?;
        let mesh_draws = if stops.is_empty() {
            mesh_draws.to_vec()
        } else {
            rebased(None, mesh_draws, |draw: &ResidentMeshDraw| {
                draw.with_stops_from(stops_mark)
            })?
        };
        let mesh_indices = rebased(
            None,
            gradient_mesh_indices.get(mark.mesh_indices..)?,
            |index: &u32| index.checked_sub(mesh_vertex_mark),
        )?;
        let textured_indices = rebased(
            None,
            textured_mesh_indices.get(mark.textured_mesh_indices..)?,
            |index: &u32| index.checked_sub(textured_vertex_mark),
        )?;
        let fills = rebased(
            None,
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
        let new_indices = rebased(None, indices.get(mark.indices..)?, |index: &u32| {
            index.checked_sub(vertex_mark)
        })?;

        let fresh_batches = tess_batches.get(mark.tess_batches.len..)?;
        let last_batch = match mark.tess_batches.len.checked_sub(1) {
            Some(last) => Some(tess_batches.get(last)?),
            None => None,
        };
        let grown = match growth(
            last_batch.map(|last| (last.index_start, last.index_count)),
            mark.tess_batches.extent,
        )? {
            Growth::Grew { start, count } => Some(TessellatedBatch {
                index_start: start,
                index_count: count,
                ..last_batch?.clone()
            }),
            Growth::None => None,
        };
        let grown_batch = grown.as_ref().map(|batch| self.ink_of_tess_batch(batch));
        let rebase = |batch: &TessellatedBatch| {
            Some(TessellatedBatch {
                index_start: batch.index_start.checked_sub(index_mark)?,
                ..batch.clone()
            })
        };
        let first = match &grown {
            Some(grown) => Some(rebase(grown)?),
            None => None,
        };
        let batches = rebased(first, fresh_batches, rebase)?;

        let fresh_resident_batches = resident_mesh_batches.get(mark.resident_mesh_batches.len..)?;
        let last_resident_batch = match mark.resident_mesh_batches.len.checked_sub(1) {
            Some(last) => Some(resident_mesh_batches.get(last)?),
            None => None,
        };
        let grown_resident = match growth(
            last_resident_batch.map(|last| (last.instance_start, last.instance_count)),
            mark.resident_mesh_batches.extent,
        )? {
            Growth::Grew { start, count } => Some(ResidentMeshBatch {
                instance_start: start,
                instance_count: count,
                ..last_resident_batch?.clone()
            }),
            Growth::None => None,
        };
        let grown_resident_batch = grown_resident
            .as_ref()
            .map(|batch| self.ink_of_resident_mesh_batch(batch));
        let rebase = |batch: &ResidentMeshBatch| {
            Some(ResidentMeshBatch {
                instance_start: batch.instance_start.checked_sub(resident_instance_mark)?,
                ..batch.clone()
            })
        };
        let first = match &grown_resident {
            Some(grown) => Some(rebase(grown)?),
            None => None,
        };
        let captured_resident_batches = rebased(first, fresh_resident_batches, rebase)?;

        // Ranges index the recording's own arenas. Its first tessellated
        // batch is the growth of the batch before the mark when that grew.
        let bases = ArenaBases {
            rects: mark.rects,
            elliptical_rects: mark.elliptical_rects,
            circles: mark.circles,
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
        };
        let fresh_runs = runs.get(mark.runs.len..)?;
        let captured_run = |run: DrawRun| {
            Some(CapturedRun {
                ink: self.ink_under_no_scissor(&run),
                kind: run.with_range(relative(run.range(), bases.of(&run))?),
            })
        };
        let grown_run = match (mark.runs.extent, mark.runs.len.checked_sub(1)) {
            (Some(end), Some(last)) => {
                let last = &runs.get(last)?.kind;
                let now = last.range();
                if now.end > end {
                    Some(captured_run(last.with_range(end..now.end))?)
                } else {
                    None
                }
            }
            _ => None,
        };
        let captured_runs = rebased(grown_run, fresh_runs, |run: &RecordedRun| {
            captured_run(run.kind.clone())
        })?;

        let mut recording = ChunkRecording {
            rects: rect_batch.instances.get(mark.rects..)?.to_vec(),
            elliptical_rects: elliptical_rect_batch
                .instances
                .get(mark.elliptical_rects..)?
                .to_vec(),
            circles: circle_batch.instances.get(mark.circles..)?.to_vec(),
            arcs: arc_batch.instances.get(mark.arcs..)?.to_vec(),
            shadows: shadow_batch.instances.get(mark.shadows..)?.to_vec(),
            linear_gradients,
            radial_gradients,
            sweep_gradients,
            glyphs,
            stops: stops.to_vec(),
            mesh_vertices: gradient_mesh_vertices.get(mark.mesh_vertices..)?.to_vec(),
            mesh_indices,
            vertices: vertices.get(mark.vertices..)?.to_vec(),
            indices: new_indices,
            tess_batches: batches,
            grown_batch,
            resident_mesh_instances: mesh_draws,
            resident_mesh_batches: captured_resident_batches,
            grown_resident_batch,
            glyph_scissors: capture_regions(glyph_scissors, mark.glyph_scissors, mark.glyphs)?,
            rect_scissors: capture_regions(rect_scissors, mark.rect_scissors, mark.rects)?,
            elliptical_rect_scissors: capture_regions(
                elliptical_rect_scissors,
                mark.elliptical_rect_scissors,
                mark.elliptical_rects,
            )?,
            circle_scissors: capture_regions(circle_scissors, mark.circle_scissors, mark.circles)?,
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
            farthest: 0.0,
            glyph_placements,
            glyph_extent: None,
            bytes: 0,
        };
        recording.glyph_extent = grid_extent(&recording.glyphs);
        recording.farthest = farthest_position(&recording);
        shrink_to_fit(&mut recording);
        recording.bytes = recording_bytes(&recording);
        Some(recording)
    }
}

/// Device-pixel bounding box `(left, top, right, bottom)` of `glyph`, matching
/// `batches/text.rs`, or `None` when the mapped corners are not finite or fall
/// outside the exact `f32` integer range (forcing per-glyph culling on splice).
fn glyph_extent_bounds(glyph: &GlyphInstance) -> Option<(i64, i64, i64, i64)> {
    const MAX_EXACT_COORD: i64 = 1 << 23;
    const MAX_EXACT_ORIGIN: f32 = (1_u32 << 22) as f32;
    let on_grid =
        glyph.transform == [1.0, 0.0, 0.0, 1.0] && glyph.origin[0] == 0.0 && glyph.origin[1] == 0.0;
    if !on_grid
        && (!glyph.origin[0].is_finite()
            || !glyph.origin[1].is_finite()
            || glyph.origin[0].abs() >= MAX_EXACT_ORIGIN
            || glyph.origin[1].abs() >= MAX_EXACT_ORIGIN)
    {
        return None;
    }
    let (x, y, w, h) = crate::record::batches::field_quad_bounds(
        glyph.transform,
        [glyph.origin[0], glyph.origin[1]],
        glyph.dst_rect,
    )?;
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
        circles,
        arcs,
        shadows,
        linear_gradients,
        radial_gradients,
        sweep_gradients,
        glyphs,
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
        rect_scissors: _,
        elliptical_rect_scissors: _,
        circle_scissors: _,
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
        farthest: _,
        glyph_placements: _,
        glyph_extent: _,
        bytes: _,
    } = recording;
    [
        farthest(rects.iter().copied()),
        farthest(elliptical_rects.iter().copied()),
        farthest(circles.iter().copied()),
        farthest(arcs.iter().copied()),
        farthest(shadows.iter().copied()),
        farthest(linear_gradients.iter().copied()),
        farthest(radial_gradients.iter().copied()),
        farthest(sweep_gradients.iter().copied()),
        farthest(glyphs.iter().copied()),
        farthest(vertices.iter().copied()),
        farthest(resident_mesh_instances.iter().copied()),
        farthest(cached_images.iter().map(|draw| draw.instance)),
        farthest(shader_fills.iter().map(|fill| fill.translate)),
    ]
    .into_iter()
    .fold(0.0, f32::max)
}

/// What all glyphs of `glyphs` cover; `None` when empty or when any glyph's
/// bounds cannot be represented exactly in `GridExtent` (forcing per-glyph
/// culling on splice).
fn grid_extent(glyphs: &[GlyphInstance]) -> Option<GridExtent> {
    const MAX_EXACT_SPAN: i64 = 1 << 24;
    let mut extent: Option<(i64, i64, i64, i64)> = None;
    for glyph in glyphs {
        let (x, y, r, b) = glyph_extent_bounds(glyph)?;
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
        grown_batch: _,
        resident_mesh_instances,
        resident_mesh_batches,
        grown_resident_batch: _,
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
        clip: _,
        cut: _,
        origin: _,
        farthest: _,
        glyph_placements,
        glyph_extent: _,
        bytes: _,
    } = recording;
    std::mem::size_of::<ChunkRecording>()
        + held(rects)
        + held(elliptical_rects)
        + held(circles)
        + held(arcs)
        + held(shadows)
        + held(linear_gradients)
        + held(radial_gradients)
        + held(sweep_gradients)
        + held(glyphs)
        + held(stops)
        + held(mesh_vertices)
        + held(mesh_indices)
        + held(vertices)
        + held(indices)
        + held(tess_batches)
        + held(resident_mesh_instances)
        + held(resident_mesh_batches)
        + held(glyph_scissors)
        + held(rect_scissors)
        + held(elliptical_rect_scissors)
        + held(circle_scissors)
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
        grown_batch: _,
        resident_mesh_instances,
        resident_mesh_batches,
        grown_resident_batch: _,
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
        clip: _,
        cut: _,
        origin: _,
        farthest: _,
        glyph_placements: _,
        glyph_extent: _,
        bytes: _,
    } = recording;
    rects.shrink_to_fit();
    elliptical_rects.shrink_to_fit();
    circles.shrink_to_fit();
    arcs.shrink_to_fit();
    shadows.shrink_to_fit();
    linear_gradients.shrink_to_fit();
    radial_gradients.shrink_to_fit();
    sweep_gradients.shrink_to_fit();
    glyphs.shrink_to_fit();
    stops.shrink_to_fit();
    mesh_vertices.shrink_to_fit();
    mesh_indices.shrink_to_fit();
    vertices.shrink_to_fit();
    indices.shrink_to_fit();
    tess_batches.shrink_to_fit();
    resident_mesh_instances.shrink_to_fit();
    resident_mesh_batches.shrink_to_fit();
    glyph_scissors.shrink_to_fit();
    rect_scissors.shrink_to_fit();
    elliptical_rect_scissors.shrink_to_fit();
    circle_scissors.shrink_to_fit();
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
            circle_batch,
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
            external_images,
            shader_fills,
            textured_mesh_vertices,
            textured_mesh_indices,
            takes_stripes: _,
            attachment_to_root,
            clip_table,
            runs,
            record_error,
        } = self;
        out.extend_from_slice(clip_table.as_bytes());
        for bytes in [
            bytemuck::cast_slice::<RectInstance, u8>(&rect_batch.instances),
            bytemuck::cast_slice(&elliptical_rect_batch.instances),
            bytemuck::cast_slice(&circle_batch.instances),
            bytemuck::cast_slice(&arc_batch.instances),
            bytemuck::cast_slice(&shadow_batch.instances),
            bytemuck::cast_slice(&linear_gradient_batch.instances),
            bytemuck::cast_slice(&radial_gradient_batch.instances),
            bytemuck::cast_slice(&sweep_gradient_batch.instances),
            bytemuck::cast_slice(&glyph_batch.instances),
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
            "{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{}{attachment_to_root:?}{record_error:?}",
            &tess_batches[..],
            &resident_mesh_batches[..],
            &glyph_scissors[..],
            &rect_scissors[..],
            &elliptical_rect_scissors[..],
            &circle_scissors[..],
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
