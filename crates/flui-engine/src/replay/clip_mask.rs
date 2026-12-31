//! Coverage masks: what a clip chain leaves of each pixel, where neither a
//! scissor nor a clip slot is the clip.
//!
//! [`tiles`] works the coverage out along the contours of the chain. The masks
//! that a pass reads and no earlier draw left lie side by side in one `R8Unorm`
//! texture, [`sheet`], which one instanced draw fills with the tiles of all.

pub(crate) mod kept;
pub(crate) mod sheet;
pub(crate) mod tiles;

use tiles::MaskTile;

use crate::{
    device::{
        domain::PreparedCost,
        encoder::FrameEncoder,
        pipeline_descriptor::{PipelineDescriptor, Stage},
        pipeline_device::PipelineDevice,
    },
    error::Result,
    resources::{GpuResources, texture_pool::PooledTexture},
};

/// The pipeline that draws the tiles of a mask, found at a set's first mask
/// or by the warm-up (ADR-0513).
#[derive(Debug, Default)]
pub(crate) struct ClipMaskPipeline(std::cell::OnceCell<wgpu::RenderPipeline>);

impl ClipMaskPipeline {
    /// Finds the pipeline, or builds it.
    pub(crate) fn find(&self, gpu: PipelineDevice<'_>) -> &wgpu::RenderPipeline {
        self.0.get_or_init(|| create_pipeline(gpu))
    }

    /// Draws `instances`, each [`placed`](MaskTile::placed), into a texture of `extent` texels, whose
    /// others are zero.
    pub(crate) fn draw(
        &self,
        gpu: PipelineDevice<'_>,
        resources: &mut GpuResources,
        encoder: &mut FrameEncoder,
        instances: &[MaskTile],
        extent: (u32, u32),
    ) -> Result<PooledTexture> {
        resources.reserve_prepared(PreparedCost::objects(2))?;
        let pipeline = self.find(gpu);
        let texture = resources.layer_texture_pool_mut().acquire(
            extent.0,
            extent.1,
            wgpu::TextureFormat::R8Unorm,
        );
        encoder.with_debug_group("FLUI Clip Mask", |encoder| {
            let buffer = (!instances.is_empty()).then(|| {
                resources.buffer_pool_mut().acquire_vertex_buffer_with_belt(
                    gpu.device(),
                    encoder.untallied(),
                    "Clip Mask Tiles",
                    bytemuck::cast_slice(instances),
                )
            });
            let mut pass = encoder.begin_clip_mask_pass(
                "Clip Mask",
                &wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: texture.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                },
            );
            if let Some(buffer) = buffer {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..4, 0..instances.len() as u32);
            }
        });
        Ok(texture)
    }
}

fn create_pipeline(gpu: PipelineDevice<'_>) -> wgpu::RenderPipeline {
    let shader = gpu.shader("Clip Mask Tiles", crate::shaders::CLIP_MASK);
    let layout = gpu.pipeline_layout("Clip Mask Tiles", &[]);
    gpu.render_pipeline(
        &layout,
        &PipelineDescriptor {
            label: "Clip Mask Tiles",
            vertex: Stage::new(&shader, "vs_main"),
            buffers: &[Some(MaskTile::layout())],
            fragment: Some((
                Stage::new(&shader, "fs_main"),
                &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            )),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
        },
    )
}
