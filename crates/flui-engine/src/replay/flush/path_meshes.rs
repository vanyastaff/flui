//! The tessellated paths of a segment: the geometry baked into its arenas and
//! the meshes resident on the GPU (ADR-0466) and the tiles of fills
//! (ADR-0512), uploaded once a flush and drawn
//! batch by batch in whichever pass replays their runs.

use std::ops::Range;

use super::{OpenPass, batch_clips::BatchClips, ordered::Triangles, scissor_texels};
use crate::{
    device::samples::PassDepth,
    error::Result,
    pipelines::variants::ShapeGeometry,
    record::{
        command_ir::{DrawSegment, PathFill, PathGeometry, ResidentMeshBatch, TessellatedBatch},
        path_cache::{PathCache, PlacedMesh},
        path_tiles::pages::PlacedTiles,
        vertex::Vertex,
    },
    replay::{GpuReplay, ReplayContext},
    shaders::keys::PipelineKey,
};

/// The vertices and indices of a segment's baked path batches.
pub(super) struct PreparedTess {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) clips: BatchClips,
}

/// The path batches of a segment that draw by instance, meshes and tiles,
/// their instances uploaded.
pub(super) struct PreparedResidentMeshes<'a> {
    cache: &'a PathCache,
    /// `segment.resident_mesh_instances`; `None` when no batch draws from a
    /// mesh or from tiles on the GPU.
    instances: Option<wgpu::Buffer>,
    baked: Option<BakedBatches>,
    pub(super) clips: BatchClips,
    /// The stops of the segment's gradients, for the batches drawn in one.
    stops: Option<wgpu::BindGroup>,
}

/// The geometry of the batches whose mesh is not on the GPU at this flush: the
/// ledger's hard limit refused it, or it was dropped (ADR-0466).
struct BakedBatches {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    /// The indices of each batch of the segment, `None` for one that is
    /// resident or draws nothing.
    batches: Vec<Option<Range<u32>>>,
}

/// Where a resident batch's draw reads its geometry.
pub(super) enum ResidentGeometry<'a> {
    Mesh {
        mesh: PlacedMesh<'a>,
        instances: &'a wgpu::Buffer,
    },
    /// Triangles already placed by each instance's transform.
    Baked {
        vertex_buffer: &'a wgpu::Buffer,
        index_buffer: &'a wgpu::Buffer,
        indices: Range<u32>,
    },
}

impl PreparedResidentMeshes<'_> {
    /// The geometry of `batch`, the segment's batch at `index` and one that
    /// draws a mesh; `None` when it
    /// draws nothing.
    pub(super) fn geometry(
        &self,
        index: usize,
        batch: &ResidentMeshBatch,
    ) -> Option<ResidentGeometry<'_>> {
        if let Some(mesh) = self.cache.resident_mesh(batch.slot, batch.generation)
            && let Some(instances) = &self.instances
        {
            return Some(ResidentGeometry::Mesh { mesh, instances });
        }
        let baked = self.baked.as_ref()?;
        Some(ResidentGeometry::Baked {
            vertex_buffer: &baked.vertex_buffer,
            index_buffer: &baked.index_buffer,
            indices: baked.batches[index].clone()?,
        })
    }

    /// Where the triangles of `batch`, the segment's batch at `index`, end in
    /// the baked buffer, if it draws them from there and they start at `end`.
    fn baked_after(&self, index: usize, batch: &ResidentMeshBatch, end: u32) -> Option<u32> {
        match self.geometry(index, batch)? {
            ResidentGeometry::Baked { indices, .. } if indices.start == end => Some(indices.end),
            _ => None,
        }
    }

    /// What `batch`, one that draws tiles, binds and draws, with the
    /// segment's instances; `None` when its entry is gone or its pages are
    /// not on the GPU.
    pub(super) fn tiles(
        &self,
        batch: &ResidentMeshBatch,
    ) -> Option<(PlacedTiles<'_>, &wgpu::Buffer)> {
        let tiles = self.cache.placed_tiles(batch.slot, batch.generation)?;
        Some((tiles, self.instances.as_ref()?))
    }

    /// The local positions of `batch`'s mesh, which the cache keeps whether or
    /// not the mesh is resident.
    pub(super) fn positions(&self, batch: &ResidentMeshBatch) -> Option<&[[f32; 2]]> {
        let (positions, _) = self.cache.cpu_mesh(batch.slot, batch.generation)?;
        Some(positions)
    }
}

/// What the path batches drawn so far in a run left bound.
#[derive(Default)]
struct BoundPath {
    pipeline: Option<(ShapeGeometry, PipelineKey, PassDepth)>,
    clip: Option<u32>,
}

impl BoundPath {
    fn pipeline(
        &mut self,
        geometry: ShapeGeometry,
        key: PipelineKey,
        depth: PassDepth,
        open: &mut OpenPass<'_, '_>,
    ) {
        let wanted = Some((geometry, key, depth));
        if std::mem::replace(&mut self.pipeline, wanted) == wanted {
            return;
        }
        let OpenPass {
            pass,
            device,
            pipelines,
            ..
        } = open;
        let samples = pass.samples();
        pass.set_pipeline(pipelines.shape_pipeline(device, geometry, key, samples, depth));
    }
}

impl GpuReplay {
    pub(super) fn prepare_tessellated_geometry(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<PreparedTess>> {
        if segment.vertices.is_empty() || segment.tess_batches.is_empty() {
            return Ok(None);
        }
        let clips = BatchClips::prepare(
            segment
                .tess_batches
                .iter()
                .map(|batch| (batch.clip, batch.pipeline_key)),
            &mut self.unclipped_path_bind_group,
            ctx.device,
            ctx.pipelines.shape_clip_bind_group_layout(),
            ctx.resources,
            ctx.encoder,
        )?;
        let (vertex_buffer, index_buffer) = ctx
            .resources
            .buffer_pool_mut()
            .acquire_vertex_and_index_buffers_with_belt(
                ctx.device,
                ctx.encoder.untallied(),
                "Shape Vertex Buffer",
                bytemuck::cast_slice(&segment.vertices),
                "Shape Index Buffer",
                bytemuck::cast_slice(&segment.indices),
            );
        Ok(Some(PreparedTess {
            vertex_buffer: vertex_buffer.clone(),
            index_buffer: index_buffer.clone(),
            clips,
        }))
    }

    /// Prepares the segment's resident batches: their clips, their 40-byte
    /// instances, those in gradients counting their headers from the stop the
    /// segment's own are at in the table of `stops`, and the baked geometry of
    /// those whose mesh is not on the GPU (ADR-0466 §2).
    pub(super) fn prepare_resident_meshes<'a>(
        &mut self,
        segment: &DrawSegment,
        (stops, base_stop): (Option<&wgpu::BindGroup>, u32),
        ctx: &mut ReplayContext<'a>,
    ) -> Result<Option<PreparedResidentMeshes<'a>>> {
        let Some(cache) = ctx.path_cache else {
            return Ok(None);
        };
        if segment.resident_mesh_batches.is_empty() || segment.resident_mesh_instances.is_empty() {
            return Ok(None);
        }
        let clips = BatchClips::prepare(
            segment
                .resident_mesh_batches
                .iter()
                .map(|batch| (batch.clip, batch.pipeline_key)),
            &mut self.unclipped_path_bind_group,
            ctx.device,
            ctx.pipelines.shape_clip_bind_group_layout(),
            ctx.resources,
            ctx.encoder,
        )?;
        // Whether a batch draws its entry's geometry from the GPU, by the
        // segment's instances.
        let on_gpu = |batch: &ResidentMeshBatch| match batch.geometry {
            PathGeometry::Mesh => cache.resident_mesh(batch.slot, batch.generation).is_some(),
            PathGeometry::Tiles | PathGeometry::HardTiles => {
                cache.placed_tiles(batch.slot, batch.generation).is_some()
            }
        };
        let instances = segment.resident_mesh_batches.iter().any(on_gpu).then(|| {
            ctx.resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    ctx.device,
                    ctx.encoder.untallied(),
                    "Resident Mesh Instance Buffer",
                    self.gradient_stops.rebased_paths(segment, base_stop),
                )
                .clone()
        });
        // Tiles have no baked form, and neither has a mesh in a gradient, which a
        // frame draws from triangles only once they are on the GPU
        // (`DrawBatcher::settle_fills`): a batch whose entry is gone draws nothing.
        let baked = if segment
            .resident_mesh_batches
            .iter()
            .all(|batch| !has_baked_form(batch) || on_gpu(batch))
        {
            None
        } else {
            bake_batches(segment, cache, ctx)
        };
        Ok(Some(PreparedResidentMeshes {
            cache,
            instances,
            baked,
            clips,
            stops: stops.cloned(),
        }))
    }

    /// Draws the baked batches of `range` that `triangles` holds in `open`, those one draw can
    /// cover in one: runs joined at the seal bring batches recorded apart next to
    /// each other (ADR-0488).
    pub(super) fn replay_tessellated_geometry(
        &self,
        segment: &DrawSegment,
        range: Range<usize>,
        prepared: &PreparedTess,
        triangles: Triangles,
        open: &mut OpenPass<'_, '_>,
    ) {
        open.pass
            .set_vertex_buffer(0, prepared.vertex_buffer.slice(..));
        open.pass
            .set_index_buffer(prepared.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut bound = BoundPath::default();
        let mut active_scissor = None;
        let mut next = range.start;
        for joined in segment.tess_batches[range].chunk_by(TessellatedBatch::runs_on_into) {
            let index = next;
            next += joined.len();
            let [batch, ..] = joined else { continue };
            if !triangles.hold(batch.edges) {
                continue;
            }
            let Some(scissor) = scissor_texels(batch.scissor, open.size, self.attachment_origin)
            else {
                continue;
            };
            if active_scissor != Some(scissor) {
                open.pass.set_scissor(scissor);
                active_scissor = Some(scissor);
            }
            let depth = PassDepth::for_draw(open.pass.depth_use(), batch.single_coverage);
            bound.pipeline(ShapeGeometry::Baked, batch.pipeline_key, depth, open);
            prepared
                .clips
                .bind_after(&mut bound.clip, index, &mut open.pass);
            open.pass.step_single_coverage(depth, open.size);
            let count: u32 = joined.iter().map(|batch| batch.index_count).sum();
            open.pass
                .draw_indexed(batch.index_start..batch.index_start + count, 0, 0..1);
        }
    }

    /// Draws the path batches of `range` in `open`, each from its mesh or its
    /// tiles.
    pub(super) fn replay_resident_meshes(
        &self,
        segment: &DrawSegment,
        range: Range<usize>,
        prepared: &PreparedResidentMeshes<'_>,
        open: &mut OpenPass<'_, '_>,
    ) {
        let mut bound = BoundPath::default();
        let mut instances_bound = false;
        let mut stops_bound = false;
        let mut bound_geometry = None;
        let mut active_scissor = None;
        let batches = &segment.resident_mesh_batches;
        let mut next = range.start;
        while next < range.end {
            let index = next;
            next += 1;
            let batch = &batches[index];
            let geometry = match batch.geometry {
                PathGeometry::Mesh => prepared.geometry(index, batch).map(DrawnPath::Mesh),
                PathGeometry::Tiles | PathGeometry::HardTiles => prepared
                    .tiles(batch)
                    .map(|(tiles, instances)| DrawnPath::Tiles { tiles, instances }),
            };
            let Some(mut geometry) = geometry else {
                continue;
            };
            // One draw covers the batches that go on from this one: the rows
            // of a list each draw the same icon, and a run that was joined
            // holds a batch for each. Baked batches have their triangles in one
            // buffer, whatever their shapes.
            let mut covered = batch.instances();
            if let DrawnPath::Mesh(ResidentGeometry::Baked { indices, .. }) = &mut geometry {
                while next < range.end
                    && batches[next - 1].draws_in_state_of(&batches[next])
                    && let Some(more) = prepared.baked_after(next, &batches[next], indices.end)
                {
                    indices.end = more;
                    next += 1;
                }
            } else {
                while next < range.end && batches[next - 1].runs_on_into(&batches[next]) {
                    covered.end = batches[next].instances().end;
                    next += 1;
                }
            }
            let Some(scissor) = scissor_texels(batch.scissor, open.size, self.attachment_origin)
            else {
                continue;
            };
            if active_scissor != Some(scissor) {
                open.pass.set_scissor(scissor);
                active_scissor = Some(scissor);
            }
            let depth = PassDepth::for_draw(open.pass.depth_use(), batch.single_coverage);
            let pipeline = match (&geometry, batch.fill) {
                (DrawnPath::Mesh(ResidentGeometry::Baked { .. }), _) => ShapeGeometry::Baked,
                (DrawnPath::Mesh(_), PathFill::Color) => ShapeGeometry::Resident,
                (DrawnPath::Mesh(_), PathFill::Gradient) => ShapeGeometry::GradientResident,
                (DrawnPath::Tiles { .. }, PathFill::Color) => ShapeGeometry::Tiles,
                (DrawnPath::Tiles { .. }, PathFill::Gradient) => ShapeGeometry::GradientTiles,
            };
            if batch.fill == PathFill::Gradient && !std::mem::replace(&mut stops_bound, true) {
                let stops = prepared.stops.as_ref();
                let stops =
                    stops.expect("BUG: a segment with a path in a gradient packed its stops");
                open.pass.set_bind_group(STOPS_GROUP, stops, &[]);
            }
            bound.pipeline(pipeline, batch.pipeline_key, depth, open);
            prepared
                .clips
                .bind_after(&mut bound.clip, index, &mut open.pass);
            open.pass.step_single_coverage(depth, open.size);
            match geometry {
                DrawnPath::Mesh(ResidentGeometry::Mesh { mesh, instances }) => {
                    if bound_geometry.replace(BoundGeometry::Mesh(mesh.pages))
                        != Some(BoundGeometry::Mesh(mesh.pages))
                    {
                        open.pass.set_vertex_buffer(0, mesh.positions.slice(..));
                        open.pass
                            .set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    }
                    if !std::mem::replace(&mut instances_bound, true) {
                        open.pass.set_vertex_buffer(1, instances.slice(..));
                    }
                    open.pass.draw_indexed(mesh.drawn, 0, covered);
                }
                DrawnPath::Mesh(ResidentGeometry::Baked {
                    vertex_buffer,
                    index_buffer,
                    indices,
                }) => {
                    if bound_geometry.replace(BoundGeometry::Baked) != Some(BoundGeometry::Baked) {
                        open.pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                        open.pass
                            .set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    }
                    open.pass.draw_indexed(indices, 0, 0..1);
                }
                DrawnPath::Tiles { tiles, instances } => {
                    if bound_geometry.replace(BoundGeometry::Tiles(tiles.pages))
                        != Some(BoundGeometry::Tiles(tiles.pages))
                    {
                        open.pass.set_vertex_buffer(0, tiles.vertices.slice(..));
                        open.pass
                            .set_index_buffer(tiles.indices.slice(..), wgpu::IndexFormat::Uint32);
                        open.pass.set_bind_group(SHEET_GROUP, tiles.sheet, &[]);
                    }
                    if !std::mem::replace(&mut instances_bound, true) {
                        open.pass.set_vertex_buffer(1, instances.slice(..));
                    }
                    open.pass.draw_indexed(tiles.drawn, 0, covered);
                }
            }
        }
    }
}

/// Whether `batch` can be drawn from triangles placed on the CPU.
fn has_baked_form(batch: &ResidentMeshBatch) -> bool {
    batch.geometry == PathGeometry::Mesh && batch.fill == PathFill::Color
}

/// The group that binds the stops of a path's gradient (`PATH_FILL_GRADIENT`).
const STOPS_GROUP: u32 = 2;

/// The group that binds the sheet of a page's pieces (`include/path_coverage.wgsl`).
pub(super) const SHEET_GROUP: u32 = 3;

/// Whose vertices and indices are bound, by the pages they lie in. Tiles bind
/// their sheet beside them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundGeometry {
    Baked,
    Mesh([u16; 2]),
    Tiles([u16; 3]),
}

/// What one batch draws from.
enum DrawnPath<'a> {
    Mesh(ResidentGeometry<'a>),
    Tiles {
        tiles: PlacedTiles<'a>,
        instances: &'a wgpu::Buffer,
    },
}

/// Uploads the triangles of every batch of `segment` whose mesh is not on the
/// GPU, each instance placed by its own transform.
fn bake_batches(
    segment: &DrawSegment,
    cache: &PathCache,
    ctx: &mut ReplayContext<'_>,
) -> Option<BakedBatches> {
    if !segment.resident_mesh_batches.iter().any(|batch| {
        has_baked_form(batch) && cache.resident_mesh(batch.slot, batch.generation).is_none()
    }) {
        return None;
    }
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let batches = segment
        .resident_mesh_batches
        .iter()
        .map(|batch| {
            if !has_baked_form(batch) || cache.resident_mesh(batch.slot, batch.generation).is_some()
            {
                return None;
            }
            let (positions, mesh_indices) = cache.cpu_mesh(batch.slot, batch.generation)?;
            let start = indices.len() as u32;
            for instance in segment.mesh_instances(batch) {
                let base = vertices.len() as u32;
                vertices.extend(positions.iter().map(|&position| {
                    Vertex::new(instance.place(position), instance.color, [0.0, 0.0])
                }));
                indices.extend(mesh_indices.iter().map(|index| index + base));
            }
            let end = indices.len() as u32;
            (start < end).then_some(start..end)
        })
        .collect();
    if indices.is_empty() {
        return None;
    }
    let (vertex_buffer, index_buffer) = ctx
        .resources
        .buffer_pool_mut()
        .acquire_vertex_and_index_buffers_with_belt(
            ctx.device,
            ctx.encoder.untallied(),
            "Baked Resident Mesh Vertex Buffer",
            bytemuck::cast_slice(&vertices),
            "Baked Resident Mesh Index Buffer",
            bytemuck::cast_slice(&indices),
        );
    Some(BakedBatches {
        vertex_buffer: vertex_buffer.clone(),
        index_buffer: index_buffer.clone(),
        batches,
    })
}
