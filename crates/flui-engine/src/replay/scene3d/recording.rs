//! A `Scene3d`'s passes as an owned recording, encoded on the encode worker
//! or on the replaying thread (ADR-0432).
//!
//! The replaying thread prepares everything that needs the painter's state
//! (meshes resident, instances batched and written into the frame buffer,
//! bind groups taken from the cache, the targets of each pass taken,
//! timestamps reserved) and fills a [`Scene3dRecording`] with clones of the
//! handles. [`Scene3dRecording::record`] then encodes the passes in the order
//! they were prepared, creating nothing and reading nothing else: each batch
//! is one `draw_indexed` over its range of the instance buffer (ADR-0434).

use std::{num::NonZeroU64, ops::Range};

use crate::device::{
    encode_worker::SideRecording,
    encoder::{CountedPass, FrameEncoder},
    timestamps::PassStamp,
};

use super::{
    batches::InstanceBatcher,
    passes::{ScenePass, draw_composite},
    pipelines::SidedPipelines,
    uniforms::MESH_INSTANCE_SIZE,
};

/// A mesh's buffers, cloned from the scene cache for one frame.
pub(super) struct MeshBuffers {
    pub(super) vertex: wgpu::Buffer,
    pub(super) index: wgpu::Buffer,
    pub(super) index_count: u32,
}

/// Instances of one mesh drawn into the shadow map: every batch of the mesh.
pub(super) struct ShadowBatch {
    pub(super) mesh: MeshBuffers,
    /// Positions in the scene's instance array.
    pub(super) instances: Range<u32>,
}

/// Instances of one mesh and one material drawn by the PBR or WBOIT pass.
pub(super) struct MeshBatch {
    pub(super) mesh: MeshBuffers,
    /// The batch's group in [`Scene3dRecording::material_groups`].
    pub(super) material: u32,
    pub(super) double_sided: bool,
    /// Positions in the scene's instance array.
    pub(super) instances: Range<u32>,
    /// How far from the camera the farthest of them is, where their texture may cover a pixel in
    /// part.
    pub(super) distance: Option<f32>,
}

/// What a pass of a recording draws, and with which pipelines.
pub(super) enum SceneDraws {
    /// The meshes' depths into a directional light's shadow map.
    Shadow { pipeline: wgpu::RenderPipeline },
    /// The lit colour of the opaque batches.
    Opaque { pipelines: SidedPipelines },
    /// The translucent batches into the accumulation and weight targets,
    /// tested against the opaque batches' depth.
    Translucent { pipeline: wgpu::RenderPipeline },
    /// The accumulated colour over the scene's image.
    Composite {
        pipeline: wgpu::RenderPipeline,
        group: wgpu::BindGroup,
    },
}

/// A pass of a recording: what it draws into, its reserved stamp, its draws.
struct RecordedPass {
    pass: ScenePass,
    stamp: Option<PassStamp>,
    draws: SceneDraws,
}

/// A prepared `Scene3d` whose passes have not been encoded yet. Its vectors
/// keep their capacity from frame to frame: the replay takes a spare one,
/// fills it, and gets it back once it is recorded.
#[derive(Default)]
pub(crate) struct Scene3dRecording {
    /// In the order they run.
    passes: Vec<RecordedPass>,
    /// The frame buffer holding the scene's region.
    pub(super) frame_buffer: Option<wgpu::Buffer>,
    /// The region's first byte: the dynamic offset of the scene uniforms.
    pub(super) scene_offset: u32,
    /// The byte of the region where the instance array starts.
    pub(super) instance_offset: u64,
    pub(super) shadow_group: Option<wgpu::BindGroup>,
    pub(super) scene_group: Option<wgpu::BindGroup>,
    /// One group per distinct material binding, by material index.
    pub(super) material_groups: Vec<wgpu::BindGroup>,
    pub(super) shadow_batches: Vec<ShadowBatch>,
    pub(super) opaque_batches: Vec<MeshBatch>,
    pub(super) translucent_batches: Vec<MeshBatch>,
}

impl Scene3dRecording {
    /// Drops the handles it holds, keeping the vectors' capacity.
    pub(super) fn clear(&mut self) {
        self.passes.clear();
        self.frame_buffer = None;
        self.scene_offset = 0;
        self.instance_offset = 0;
        self.shadow_group = None;
        self.scene_group = None;
        self.material_groups.clear();
        self.shadow_batches.clear();
        self.opaque_batches.clear();
        self.translucent_batches.clear();
    }

    /// Adds `pass`, which draws `draws` after the passes added before it.
    /// `encoder` reserves its stamp, so the passes of a frame are timed in the
    /// order they run whichever encoder records them.
    pub(super) fn push_pass(
        &mut self,
        pass: ScenePass,
        draws: SceneDraws,
        encoder: &mut FrameEncoder,
    ) {
        let stamp = encoder.reserve_pass(pass.label());
        self.passes.push(RecordedPass { pass, stamp, draws });
    }

    /// Fills the batches from what `batcher` arranged, with the buffers
    /// `mesh_buffers` finds for a mesh; the shadow batches too where the scene
    /// `casts_shadow`.
    pub(super) fn fill_batches(
        &mut self,
        batcher: &InstanceBatcher,
        casts_shadow: bool,
        mesh_buffers: impl Fn(&NonZeroU64) -> MeshBuffers,
    ) {
        let mut shadow_mesh = None;
        for (key, positions, distance) in batcher.batches() {
            if casts_shadow {
                // A mesh's batches are adjacent, so its instances form one run.
                match self.shadow_batches.last_mut() {
                    Some(last) if shadow_mesh == Some(key.mesh) => {
                        last.instances.end = positions.end;
                    }
                    _ => self.shadow_batches.push(ShadowBatch {
                        mesh: mesh_buffers(&key.mesh),
                        instances: positions.clone(),
                    }),
                }
                shadow_mesh = Some(key.mesh);
            }
            let batches = if key.translucent {
                &mut self.translucent_batches
            } else {
                &mut self.opaque_batches
            };
            batches.push(MeshBatch {
                mesh: mesh_buffers(&key.mesh),
                material: key.material,
                double_sided: key.double_sided,
                instances: positions,
                distance,
            });
        }
        // An opaque material writes depth where its texture covers a pixel in part, so what is
        // behind it is drawn before it: the untextured batches, then the others from the farthest.
        self.opaque_batches.sort_unstable_by(|a, b| {
            let order = match (a.distance, b.distance) {
                (Some(a), Some(b)) => b.total_cmp(&a),
                (a, b) => a.is_some().cmp(&b.is_some()),
            };
            order.then(a.instances.start.cmp(&b.instances.start))
        });
    }

    /// The passes prepared so far.
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn pass_count(&self) -> usize {
        self.passes.len()
    }

    fn draw_shadow(&self, render: &mut CountedPass<'_>, pipeline: &wgpu::RenderPipeline) {
        render.set_pipeline(pipeline);
        let (Some(buffer), Some(group)) = (&self.frame_buffer, &self.shadow_group) else {
            return;
        };
        render.set_bind_group(0, group, &[self.scene_offset]);
        for batch in &self.shadow_batches {
            self.draw(render, buffer, &batch.mesh, &batch.instances);
        }
    }

    /// Binds the scene group, then draws each batch, setting a pipeline or a
    /// material group only where it differs from the batch before.
    fn draw_batches<'p>(
        &self,
        render: &mut CountedPass<'_>,
        batches: &[MeshBatch],
        pipeline_of: impl Fn(&MeshBatch) -> &'p wgpu::RenderPipeline,
    ) {
        let (Some(buffer), Some(scene_group)) = (&self.frame_buffer, &self.scene_group) else {
            return;
        };
        render.set_bind_group(0, scene_group, &[self.scene_offset]);
        let mut bound_pipeline: Option<&wgpu::RenderPipeline> = None;
        let mut bound_material: Option<u32> = None;
        for batch in batches {
            let pipeline = pipeline_of(batch);
            if bound_pipeline != Some(pipeline) {
                render.set_pipeline(pipeline);
                bound_pipeline = Some(pipeline);
            }
            if bound_material != Some(batch.material) {
                render.set_bind_group(1, &self.material_groups[batch.material as usize], &[]);
                bound_material = Some(batch.material);
            }
            self.draw(render, buffer, &batch.mesh, &batch.instances);
        }
    }

    /// One `draw_indexed` of `mesh` over the instances at `positions`: the
    /// instance buffer is bound from the first of them, so the draw's
    /// instance range starts at zero on every backend.
    fn draw(
        &self,
        render: &mut CountedPass<'_>,
        buffer: &wgpu::Buffer,
        mesh: &MeshBuffers,
        positions: &Range<u32>,
    ) {
        let start = self.instance_offset + u64::from(positions.start) * MESH_INSTANCE_SIZE;
        let end = self.instance_offset + u64::from(positions.end) * MESH_INSTANCE_SIZE;
        render.set_vertex_buffer(0, mesh.vertex.slice(..));
        render.set_vertex_buffer(1, buffer.slice(start..end));
        render.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
        render.draw_indexed(0..mesh.index_count, 0, 0..positions.end - positions.start);
    }
}

impl SideRecording for Scene3dRecording {
    fn record(&mut self, _device: &wgpu::Device, encoder: &mut FrameEncoder) {
        let passes = std::mem::take(&mut self.passes);
        encoder.with_debug_group("FLUI 3D Scene Passes", |encoder| {
            for RecordedPass { pass, stamp, draws } in &passes {
                let mut render = pass.begin_reserved(stamp.clone(), encoder);
                match draws {
                    SceneDraws::Shadow { pipeline } => self.draw_shadow(&mut render, pipeline),
                    SceneDraws::Opaque { pipelines } => {
                        self.draw_batches(&mut render, &self.opaque_batches, |batch| {
                            pipelines.of(batch.double_sided)
                        });
                    }
                    SceneDraws::Translucent { pipeline } => {
                        self.draw_batches(&mut render, &self.translucent_batches, |_| pipeline);
                    }
                    SceneDraws::Composite { pipeline, group } => {
                        draw_composite(&mut render, pipeline, group);
                    }
                }
            }
        });
        self.passes = passes;
        self.clear();
    }
}
