//! Coverage masks: what a clip chain leaves of each pixel, where neither a
//! scissor nor a clip slot is the clip.
//!
//! [`tiles`] works the coverage out along the contours of the chain, and one
//! instanced draw puts its tiles into an `R8Unorm` texture that the draws
//! under the clip read.

pub(crate) mod kept;
pub(crate) mod tiles;

use tiles::{MaskTile, MaskTiles};

use crate::{
    device::{domain::PreparedCost, encoder::FrameEncoder, pipeline_device::PipelineDevice},
    error::Result,
    resources::{GpuResources, texture_pool::PooledTexture},
};

/// The pipeline that draws the tiles of a mask. Built at its first mask, or
/// ahead of the frames by the warm-up worker (ADR-0456 §6).
#[derive(Clone, Debug, Default)]
pub(crate) struct ClipMaskPipeline(std::cell::OnceCell<wgpu::RenderPipeline>);

impl ClipMaskPipeline {
    /// Builds the pipeline if it is still to be built.
    pub(crate) fn build(&self, gpu: PipelineDevice<'_>) -> &wgpu::RenderPipeline {
        self.0.get_or_init(|| create_pipeline(gpu))
    }

    /// Takes the pipeline of `other` when this one has none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&self, other: Self) {
        if let Some(built) = other.0.into_inner() {
            let _ = self.0.set(built);
        }
    }

    /// Draws `tiles` into a mask of `extent` pixels, whose others are zero.
    pub(crate) fn draw(
        &self,
        gpu: PipelineDevice<'_>,
        resources: &mut GpuResources,
        encoder: &mut FrameEncoder,
        tiles: &MaskTiles,
        extent: (u32, u32),
    ) -> Result<PooledTexture> {
        let first_use = usize::from(self.0.get().is_none());
        resources.reserve_prepared(PreparedCost::objects(2 + first_use))?;
        let pipeline = self.build(gpu);
        let texture = resources.layer_texture_pool_mut().acquire(
            extent.0,
            extent.1,
            wgpu::TextureFormat::R8Unorm,
        );
        let instances = tiles.tiles();
        encoder.with_debug_group("FLUI Clip Mask", |encoder| {
            let buffer = (!instances.is_empty()).then(|| {
                resources.buffer_pool_mut().acquire_vertex_buffer_with_belt(
                    gpu.device(),
                    encoder.untallied(),
                    "Clip Mask Tiles",
                    bytemuck::cast_slice(instances),
                )
            });
            let mut pass = encoder.begin_clip_mask_pass(&wgpu::RenderPassDescriptor {
                label: Some("Clip Mask"),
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
            });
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
    let shader = gpu.shader_module("Clip Mask Tiles", crate::shaders::CLIP_MASK);
    let layout = gpu
        .device()
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Clip Mask Tiles"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
    gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Clip Mask Tiles"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(MaskTile::layout())],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::R8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}
