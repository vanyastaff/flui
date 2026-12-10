//! A `Scene3d`'s shadow and PBR passes as an owned recording, encoded on the
//! encode worker or on the replaying thread (ADR-0432).
//!
//! The replaying thread prepares everything that needs the painter's state
//! (the scene's graph compiled, meshes resident, material views resolved,
//! uniforms written into the frame's ring, attachments sized, timestamp
//! slots taken) and fills a [`Scene3dRecording`] with clones of the handles.
//! [`Scene3dRecording::record`] then creates the bind groups and encodes the
//! passes in the order the scene's compiled schedule gave, reading nothing
//! else.

use crate::{
    frame::{encode_worker::SideRecording, encoder::FrameEncoder},
    resources::uniform_pool::UniformSlice,
};
/// The bytes a shadow draw binds of its run element.
const SHADOW_UNIFORMS_SIZE: u64 = std::mem::size_of::<super::uniforms::ShadowUniforms>() as u64;
/// The bytes a PBR draw binds of its run element.
const INSTANCE_UNIFORMS_SIZE: u64 =
    std::mem::size_of::<super::uniforms::Instance3dUniforms>() as u64;

/// A mesh's buffers, cloned from the scene cache for one frame.
pub(super) struct MeshBuffers {
    pub(super) vertex: wgpu::Buffer,
    pub(super) index: wgpu::Buffer,
    pub(super) index_count: u32,
}

/// One instance drawn into the shadow map.
pub(super) struct ShadowDraw {
    pub(super) mesh: MeshBuffers,
    /// The draw's uniforms: an offset into its kind's run in the recording.
    pub(super) uniform_offset: u64,
}

/// One instance drawn by the PBR pass.
pub(super) struct PbrDraw {
    pub(super) mesh: MeshBuffers,
    pub(super) double_sided: bool,
    /// The draw's uniforms: an offset into the PBR run of the recording.
    pub(super) uniform_offset: u64,
    /// The draw's index in [`Scene3dRecording::materials`].
    pub(super) material: usize,
}

/// The views a material binds; instances that bind the same three views
/// share one bind group.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct MaterialBinding {
    pub(super) base: wgpu::TextureView,
    pub(super) metallic_roughness: wgpu::TextureView,
    pub(super) normal: wgpu::TextureView,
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

/// The directional light's depth-only pass.
pub(super) struct ShadowPass {
    pub(super) label: &'static str,
    pub(super) depth: wgpu::TextureView,
    pub(super) depth_ops: wgpu::Operations<f32>,
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) timestamps: Option<TimestampSlots>,
}

/// The PBR pipelines of the pass's sample count.
pub(super) struct PbrPipelines {
    pub(super) cull: wgpu::RenderPipeline,
    pub(super) twosided: wgpu::RenderPipeline,
    pub(super) blend: wgpu::RenderPipeline,
}

/// The lit colour pass: opaque instances, then blended ones back to front.
pub(super) struct PbrPass {
    pub(super) label: &'static str,
    /// The colour attachment: the MSAA target when `resolve` is set, the
    /// resolved output otherwise.
    pub(super) color: wgpu::TextureView,
    pub(super) resolve: Option<wgpu::TextureView>,
    pub(super) color_ops: wgpu::Operations<wgpu::Color>,
    pub(super) depth: wgpu::TextureView,
    pub(super) depth_ops: wgpu::Operations<f32>,
    pub(super) pipelines: PbrPipelines,
    pub(super) scene_layout: wgpu::BindGroupLayout,
    pub(super) scene_uniforms: UniformSlice,
    pub(super) shadow_view: wgpu::TextureView,
    pub(super) shadow_sampler: wgpu::Sampler,
    pub(super) instance_layout: wgpu::BindGroupLayout,
    pub(super) material_sampler: wgpu::Sampler,
    pub(super) timestamps: Option<TimestampSlots>,
}

/// A scene pass, in the order of the scene's compiled schedule.
pub(super) enum Scene3dPass {
    Shadow(ShadowPass),
    Pbr(Box<PbrPass>),
}

/// A prepared `Scene3d` whose passes have not been encoded yet. Its vectors
/// keep their capacity from frame to frame: the replay takes a spare one,
/// fills it, and gets it back once it is recorded.
#[derive(Default)]
pub(crate) struct Scene3dRecording {
    pub(super) passes: smallvec::SmallVec<[Scene3dPass; 2]>,
    pub(super) shadow_draws: Vec<ShadowDraw>,
    pub(super) opaque_draws: Vec<PbrDraw>,
    /// Blended instances, already sorted back to front.
    pub(super) blend_draws: Vec<PbrDraw>,
    /// The shadow draws' uniforms, written as one run.
    pub(super) shadow_uniforms: Option<UniformSlice>,
    /// The distinct materials the PBR draws bind.
    pub(super) materials: Vec<MaterialBinding>,
    /// Scratch: each material's index in `materials`.
    pub(super) material_index: rustc_hash::FxHashMap<MaterialBinding, usize>,
    /// Scratch: one bind group per material, created as the pass records.
    pub(super) material_bind_groups: Vec<wgpu::BindGroup>,
    /// The PBR draws' uniforms, written as one run.
    pub(super) instance_uniforms: Option<UniformSlice>,
}

impl Scene3dRecording {
    /// Drops the handles it holds, keeping the vectors' capacity.
    pub(super) fn clear(&mut self) {
        self.passes.clear();
        self.shadow_draws.clear();
        self.opaque_draws.clear();
        self.blend_draws.clear();
        self.shadow_uniforms = None;
        self.instance_uniforms = None;
        self.materials.clear();
        self.material_index.clear();
        self.material_bind_groups.clear();
    }

    fn record_shadow(&self, device: &wgpu::Device, pass: &ShadowPass, encoder: &mut FrameEncoder) {
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass.label),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &pass.depth,
                depth_ops: Some(pass.depth_ops),
                stencil_ops: None,
            }),
            timestamp_writes: pass.timestamps.as_ref().map(TimestampSlots::writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        render.set_pipeline(&pass.pipeline);
        let Some(run) = self.shadow_uniforms.as_ref() else {
            return;
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FLUI Scene3d Shadow BG"),
            layout: &pass.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: run.element(0, SHADOW_UNIFORMS_SIZE),
            }],
        });
        for draw in &self.shadow_draws {
            render.set_bind_group(0, &bind_group, &[dynamic_offset(draw.uniform_offset)]);
            draw_mesh(&mut render, &draw.mesh);
        }
    }

    fn record_pbr(&mut self, device: &wgpu::Device, pass: &PbrPass, encoder: &mut FrameEncoder) {
        let scene_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FLUI Scene3d Scene BG"),
            layout: &pass.scene_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pass.scene_uniforms.as_binding_resource(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&pass.shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&pass.shadow_sampler),
                },
            ],
        });
        self.material_bind_groups.clear();
        if let Some(run) = self.instance_uniforms.as_ref() {
            for material in &self.materials {
                self.material_bind_groups
                    .push(material_bind_group(device, pass, run, material));
            }
        }
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(pass.label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &pass.color,
                resolve_target: pass.resolve.as_ref(),
                depth_slice: None,
                ops: pass.color_ops,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &pass.depth,
                depth_ops: Some(pass.depth_ops),
                stencil_ops: None,
            }),
            timestamp_writes: pass.timestamps.as_ref().map(TimestampSlots::writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        render.set_bind_group(0, &scene_bind_group, &[]);
        for draw in &self.opaque_draws {
            render.set_pipeline(if draw.double_sided {
                &pass.pipelines.twosided
            } else {
                &pass.pipelines.cull
            });
            render.set_bind_group(
                1,
                &self.material_bind_groups[draw.material],
                &[dynamic_offset(draw.uniform_offset)],
            );
            draw_mesh(&mut render, &draw.mesh);
        }
        if !self.blend_draws.is_empty() {
            render.set_pipeline(&pass.pipelines.blend);
            for draw in &self.blend_draws {
                render.set_bind_group(
                    1,
                    &self.material_bind_groups[draw.material],
                    &[dynamic_offset(draw.uniform_offset)],
                );
                draw_mesh(&mut render, &draw.mesh);
            }
        }
    }
}

impl SideRecording for Scene3dRecording {
    fn record(&mut self, device: &wgpu::Device, encoder: &mut FrameEncoder) {
        let passes = std::mem::take(&mut self.passes);
        for pass in &passes {
            match pass {
                Scene3dPass::Shadow(shadow) => self.record_shadow(device, shadow, encoder),
                Scene3dPass::Pbr(pbr) => self.record_pbr(device, pbr, encoder),
            }
        }
        self.passes = passes;
        self.clear();
    }
}

/// An element offset as the dynamic offset `set_bind_group` takes.
fn dynamic_offset(offset: u64) -> u32 {
    u32::try_from(offset).expect("BUG: a frame's uniform run is far below 4 GiB")
}

fn material_bind_group(
    device: &wgpu::Device,
    pass: &PbrPass,
    run: &UniformSlice,
    material: &MaterialBinding,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("FLUI Scene3d Material BG"),
        layout: &pass.instance_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: run.element(0, INSTANCE_UNIFORMS_SIZE),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&pass.material_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&material.base),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&material.metallic_roughness),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&material.normal),
            },
        ],
    })
}

fn draw_mesh(render: &mut crate::frame::encoder::CountedPass<'_>, mesh: &MeshBuffers) {
    render.set_vertex_buffer(0, mesh.vertex.slice(..));
    render.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
    render.draw_indexed(0..mesh.index_count, 0, 0..1);
}
