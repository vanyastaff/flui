//! The tessellated paths of a segment: the geometry baked into its arenas and
//! the meshes resident on the GPU (ADR-0466), uploaded once a flush and drawn
//! batch by batch in whichever pass replays their runs.

use std::ops::Range;

use super::{batch_clips::BatchClips, set_clamped_scissor};
use crate::{
    device::{
        encoder::{CountedPass, FrameEncoder},
        samples::PassDepth,
    },
    error::Result,
    record::{
        command_ir::{DrawSegment, ResidentMeshBatch, TessellatedBatch},
        path_cache::{PathCache, ResidentMesh},
        vertex::Vertex,
    },
    replay::{GpuReplay, pipeline_set::PipelineSet},
    resources::GpuResources,
    shaders::keys::PipelineKey,
};

/// The vertices and indices of a segment's baked path batches.
pub(super) struct PreparedTess {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) clips: BatchClips,
}

/// The resident path batches of a segment, their instances uploaded.
pub(super) struct PreparedResidentMeshes<'a> {
    cache: &'a PathCache,
    /// `segment.resident_mesh_instances`; `None` when every batch is baked.
    instances: Option<wgpu::Buffer>,
    baked: Option<BakedBatches>,
    pub(super) clips: BatchClips,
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
        mesh: &'a ResidentMesh,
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
    /// The geometry of `batch`, the segment's batch at `index`; `None` when it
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
    pipeline: Option<(PathPipeline, PipelineKey, PassDepth)>,
    clip: Option<u32>,
}

/// The two vertex layouts a path batch draws with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PathPipeline {
    Baked,
    Resident,
}

impl BoundPath {
    fn pipeline(
        &mut self,
        which: PathPipeline,
        key: PipelineKey,
        depth: PassDepth,
        device: &wgpu::Device,
        pipelines: &mut PipelineSet,
        pass: &mut CountedPass<'_>,
    ) {
        let wanted = Some((which, key, depth));
        if std::mem::replace(&mut self.pipeline, wanted) == wanted {
            return;
        }
        let samples = pass.samples();
        pass.set_pipeline(match which {
            PathPipeline::Baked => pipelines.shape_pipeline(device, key, samples, depth),
            PathPipeline::Resident => {
                pipelines.resident_shape_pipeline(device, key, samples, depth)
            }
        });
    }
}

impl GpuReplay {
    pub(super) fn prepare_tessellated_geometry(
        &mut self,
        segment: &DrawSegment,
        device: &wgpu::Device,
        encoder: &mut FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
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
            device,
            pipelines.shape_cache_mut().clip_bind_group_layout(),
            resources,
            encoder,
        )?;
        let (vertex_buffer, index_buffer) = resources
            .buffer_pool_mut()
            .acquire_vertex_and_index_buffers_with_belt(
                device,
                encoder.untallied(),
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
    /// instances and the baked geometry of those whose mesh is not on the GPU
    /// (ADR-0466 §2).
    pub(super) fn prepare_resident_meshes<'a>(
        &mut self,
        segment: &DrawSegment,
        cache: Option<&'a PathCache>,
        device: &wgpu::Device,
        encoder: &mut FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> Result<Option<PreparedResidentMeshes<'a>>> {
        let Some(cache) = cache else {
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
            device,
            pipelines.shape_cache_mut().clip_bind_group_layout(),
            resources,
            encoder,
        )?;
        let is_resident =
            |batch: &ResidentMeshBatch| cache.resident_mesh(batch.slot, batch.generation).is_some();
        let instances = segment
            .resident_mesh_batches
            .iter()
            .any(is_resident)
            .then(|| {
                resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        device,
                        encoder.untallied(),
                        "Resident Mesh Instance Buffer",
                        bytemuck::cast_slice(&segment.resident_mesh_instances),
                    )
                    .clone()
            });
        let baked = if segment.resident_mesh_batches.iter().all(is_resident) {
            None
        } else {
            bake_batches(segment, cache, device, encoder, resources)
        };
        Ok(Some(PreparedResidentMeshes {
            cache,
            instances,
            baked,
            clips,
        }))
    }

    /// Draws the baked batches of `range` over the `size` texels of `pass`,
    /// those one draw can cover in one: runs joined at the seal bring batches
    /// recorded apart next to each other (ADR-0488).
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines and the pass are independent borrows of the frame's GPU state"
    )]
    pub(super) fn replay_tessellated_geometry(
        &self,
        segment: &DrawSegment,
        range: Range<usize>,
        prepared: &PreparedTess,
        size: (u32, u32),
        device: &wgpu::Device,
        pipelines: &mut PipelineSet,
        pass: &mut CountedPass<'_>,
    ) {
        pass.set_vertex_buffer(0, prepared.vertex_buffer.slice(..));
        pass.set_index_buffer(prepared.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut bound = BoundPath::default();
        let mut next = range.start;
        for joined in segment.tess_batches[range].chunk_by(TessellatedBatch::runs_on_into) {
            let index = next;
            next += joined.len();
            let [batch, ..] = joined else { continue };
            if !set_clamped_scissor(pass, batch.scissor, size, self.attachment_origin) {
                continue;
            }
            let depth = PassDepth::for_draw(pass.stroke_depth(), batch.single_coverage);
            bound.pipeline(
                PathPipeline::Baked,
                batch.pipeline_key,
                depth,
                device,
                pipelines,
                pass,
            );
            prepared.clips.bind_after(&mut bound.clip, index, pass);
            pass.step_single_coverage(depth, size);
            let count: u32 = joined.iter().map(|batch| batch.index_count).sum();
            pass.draw_indexed(batch.index_start..batch.index_start + count, 0, 0..1);
        }
    }

    /// Draws the resident batches of `range` over the `size` texels of `pass`.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines and the pass are independent borrows of the frame's GPU state"
    )]
    pub(super) fn replay_resident_meshes(
        &self,
        segment: &DrawSegment,
        range: Range<usize>,
        prepared: &PreparedResidentMeshes<'_>,
        size: (u32, u32),
        device: &wgpu::Device,
        pipelines: &mut PipelineSet,
        pass: &mut CountedPass<'_>,
    ) {
        let mut bound = BoundPath::default();
        let mut instances_bound = false;
        let mut baked_bound = false;
        for index in range {
            let batch = &segment.resident_mesh_batches[index];
            let Some(geometry) = prepared.geometry(index, batch) else {
                continue;
            };
            if !set_clamped_scissor(pass, batch.scissor, size, self.attachment_origin) {
                continue;
            }
            let depth = PassDepth::for_draw(pass.stroke_depth(), batch.single_coverage);
            let pipeline = match geometry {
                ResidentGeometry::Mesh { .. } => PathPipeline::Resident,
                ResidentGeometry::Baked { .. } => PathPipeline::Baked,
            };
            bound.pipeline(pipeline, batch.pipeline_key, depth, device, pipelines, pass);
            prepared.clips.bind_after(&mut bound.clip, index, pass);
            pass.step_single_coverage(depth, size);
            match geometry {
                ResidentGeometry::Mesh { mesh, instances } => {
                    pass.set_vertex_buffer(0, mesh.positions.slice(..));
                    if !std::mem::replace(&mut instances_bound, true) {
                        pass.set_vertex_buffer(1, instances.slice(..));
                    }
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    baked_bound = false;
                    pass.draw_indexed(0..mesh.index_count, 0, batch.instances());
                }
                ResidentGeometry::Baked {
                    vertex_buffer,
                    index_buffer,
                    indices,
                } => {
                    if !std::mem::replace(&mut baked_bound, true) {
                        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                        pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    }
                    pass.draw_indexed(indices, 0, 0..1);
                }
            }
        }
    }
}

/// Uploads the triangles of every batch of `segment` whose mesh is not on the
/// GPU, each instance placed by its own transform.
fn bake_batches(
    segment: &DrawSegment,
    cache: &PathCache,
    device: &wgpu::Device,
    encoder: &mut FrameEncoder,
    resources: &mut GpuResources,
) -> Option<BakedBatches> {
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let batches = segment
        .resident_mesh_batches
        .iter()
        .map(|batch| {
            if cache.resident_mesh(batch.slot, batch.generation).is_some() {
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
    let (vertex_buffer, index_buffer) = resources
        .buffer_pool_mut()
        .acquire_vertex_and_index_buffers_with_belt(
            device,
            encoder.untallied(),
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
