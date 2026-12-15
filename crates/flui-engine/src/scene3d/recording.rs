//! A `Scene3d`'s passes as an owned recording, encoded on the encode worker
//! or on the replaying thread (ADR-0432).
//!
//! The replaying thread prepares everything that needs the painter's state
//! (the scene's graph compiled, meshes resident, instances batched and
//! written into the frame buffer, bind groups taken from the cache,
//! attachments sized, timestamp slots taken) and fills a
//! [`Scene3dRecording`] with clones of the handles. [`Scene3dRecording::record`]
//! then encodes the passes in the order the scene's compiled schedule gave,
//! creating nothing and reading nothing else: each batch is one
//! `draw_indexed` over its range of the instance buffer (ADR-0434).

use std::ops::Range;

use crate::frame::{
    encode_worker::SideRecording,
    encoder::{CountedPass, FrameEncoder},
};

use super::uniforms::MESH_INSTANCE_SIZE;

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
}

/// The timestamp slots the pass profiler gave a pass.
pub(super) struct TimestampSlots {
    pub(super) query_set: wgpu::QuerySet,
    pub(super) beginning: Option<u32>,
    pub(super) end: Option<u32>,
}

impl TimestampSlots {
    pub(super) fn from_writes(writes: Option<wgpu::RenderPassTimestampWrites<'_>>) -> Option<Self> {
        writes.map(|writes| Self {
            query_set: writes.query_set.clone(),
            beginning: writes.beginning_of_pass_write_index,
            end: writes.end_of_pass_write_index,
        })
    }

    fn writes(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: self.beginning,
            end_of_pass_write_index: self.end,
        }
    }
}

/// A colour attachment: the MSAA target when `resolve` is set, the
/// single-sampled target otherwise.
pub(super) struct ColorTarget {
    pub(super) view: wgpu::TextureView,
    pub(super) resolve: Option<wgpu::TextureView>,
    pub(super) ops: wgpu::Operations<wgpu::Color>,
}

impl ColorTarget {
    fn attachment(&self) -> wgpu::RenderPassColorAttachment<'_> {
        wgpu::RenderPassColorAttachment {
            view: &self.view,
            resolve_target: self.resolve.as_ref(),
            depth_slice: None,
            ops: self.ops,
        }
    }
}

/// The scene's depth attachment as one pass uses it.
pub(super) struct DepthTarget {
    pub(super) view: wgpu::TextureView,
    pub(super) ops: wgpu::Operations<f32>,
}

impl DepthTarget {
    fn attachment(&self) -> wgpu::RenderPassDepthStencilAttachment<'_> {
        wgpu::RenderPassDepthStencilAttachment {
            view: &self.view,
            depth_ops: Some(self.ops),
            stencil_ops: None,
        }
    }
}

/// The directional light's depth-only pass.
pub(super) struct ShadowPass {
    pub(super) label: &'static str,
    pub(super) depth: DepthTarget,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) timestamps: Option<TimestampSlots>,
}

/// The lit colour pass of the opaque batches.
pub(super) struct PbrPass {
    pub(super) label: &'static str,
    pub(super) color: ColorTarget,
    pub(super) depth: DepthTarget,
    pub(super) cull: wgpu::RenderPipeline,
    pub(super) twosided: wgpu::RenderPipeline,
    pub(super) timestamps: Option<TimestampSlots>,
}

/// The translucent batches into the WBOIT accumulation and revealage
/// targets, depth-tested against the opaque batches.
pub(super) struct WboitAccumPass {
    pub(super) label: &'static str,
    pub(super) accum: ColorTarget,
    pub(super) reveal: ColorTarget,
    pub(super) depth: DepthTarget,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) timestamps: Option<TimestampSlots>,
}

/// The WBOIT targets composited over the resolved colour.
pub(super) struct WboitResolvePass {
    pub(super) label: &'static str,
    pub(super) color: ColorTarget,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) group: wgpu::BindGroup,
    pub(super) timestamps: Option<TimestampSlots>,
}

/// A scene pass, in the order of the scene's compiled schedule.
pub(super) enum Scene3dPass {
    Shadow(ShadowPass),
    Pbr(Box<PbrPass>),
    WboitAccum(Box<WboitAccumPass>),
    WboitResolve(Box<WboitResolvePass>),
}

/// A prepared `Scene3d` whose passes have not been encoded yet. Its vectors
/// keep their capacity from frame to frame: the replay takes a spare one,
/// fills it, and gets it back once it is recorded.
#[derive(Default)]
pub(crate) struct Scene3dRecording {
    pub(super) passes: smallvec::SmallVec<[Scene3dPass; 4]>,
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

    fn record_shadow(&self, pass: &ShadowPass, encoder: &mut FrameEncoder) {
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass.label),
            color_attachments: &[],
            depth_stencil_attachment: Some(pass.depth.attachment()),
            timestamp_writes: pass.timestamps.as_ref().map(TimestampSlots::writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        render.set_pipeline(&pass.pipeline);
        let (Some(buffer), Some(group)) = (&self.frame_buffer, &self.shadow_group) else {
            return;
        };
        render.set_bind_group(0, group, &[self.scene_offset]);
        for batch in &self.shadow_batches {
            self.draw(&mut render, buffer, &batch.mesh, &batch.instances);
        }
    }

    fn record_pbr(&self, pass: &PbrPass, encoder: &mut FrameEncoder) {
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass.label),
            color_attachments: &[Some(pass.color.attachment())],
            depth_stencil_attachment: Some(pass.depth.attachment()),
            timestamp_writes: pass.timestamps.as_ref().map(TimestampSlots::writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.draw_batches(&mut render, &self.opaque_batches, |batch| {
            if batch.double_sided {
                &pass.twosided
            } else {
                &pass.cull
            }
        });
    }

    fn record_wboit_accum(&self, pass: &WboitAccumPass, encoder: &mut FrameEncoder) {
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass.label),
            color_attachments: &[
                Some(pass.accum.attachment()),
                Some(pass.reveal.attachment()),
            ],
            depth_stencil_attachment: Some(pass.depth.attachment()),
            timestamp_writes: pass.timestamps.as_ref().map(TimestampSlots::writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.draw_batches(&mut render, &self.translucent_batches, |_| &pass.pipeline);
    }

    fn record_wboit_resolve(pass: &WboitResolvePass, encoder: &mut FrameEncoder) {
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass.label),
            color_attachments: &[Some(pass.color.attachment())],
            depth_stencil_attachment: None,
            timestamp_writes: pass.timestamps.as_ref().map(TimestampSlots::writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        render.set_pipeline(&pass.pipeline);
        render.set_bind_group(0, &pass.group, &[]);
        render.draw(0..3, 0..1);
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
            for pass in &passes {
                match pass {
                    Scene3dPass::Shadow(shadow) => self.record_shadow(shadow, encoder),
                    Scene3dPass::Pbr(pbr) => self.record_pbr(pbr, encoder),
                    Scene3dPass::WboitAccum(accum) => self.record_wboit_accum(accum, encoder),
                    Scene3dPass::WboitResolve(resolve) => {
                        Self::record_wboit_resolve(resolve, encoder);
                    }
                }
            }
        });
        self.passes = passes;
        self.clear();
    }
}
