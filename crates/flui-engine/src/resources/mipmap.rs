//! GPU box-filter mipmap pyramid generator.
//!
//! One fullscreen downsample pipeline per image texture format, cloned into the
//! painter's [`TextureCache`](super::texture_cache::TextureCache). It generates mip
//! levels `1..mip_level_count` on the GPU by averaging `2x2` taps in premultiplied
//! space and writing straight-alpha texels. The `Rgba8Unorm` pipeline is built with a
//! context's `PipelineLibrary` through the driver's pipeline cache (ADR-0456 §5); the
//! `Rgba16Float` one, for an image wider than sRGB (ADR-0470 §3), by the first such
//! image that takes a mip chain, so an adapter that cannot render that format never
//! builds it.

use std::sync::{Arc, OnceLock};

use super::texture_cache::{IMAGE_TEXTURE_FORMAT, WIDE_IMAGE_TEXTURE_FORMAT};
use crate::pipelines::PipelineDevice;

#[derive(Clone)]
pub(crate) struct GpuMipmapGenerator {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    /// The downsample pipeline of [`IMAGE_TEXTURE_FORMAT`].
    narrow: wgpu::RenderPipeline,
    /// The downsample pipeline of [`WIDE_IMAGE_TEXTURE_FORMAT`], shared by every clone
    /// and built by the first wide image with a mip chain.
    wide: Arc<OnceLock<wgpu::RenderPipeline>>,
}

impl GpuMipmapGenerator {
    /// The pipelines a generator builds with its library: the `Rgba8Unorm` one.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const PIPELINES: u32 = 1;

    pub(crate) fn new(gpu: PipelineDevice<'_>) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Mipmap Downsample Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::MIPMAP_DOWNSAMPLE,
            )),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Mipmap BindGroupLayout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Mipmap PipelineLayout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let narrow = Self::pipeline(gpu, &pipeline_layout, &shader, IMAGE_TEXTURE_FORMAT);
        Self {
            layout,
            pipeline_layout,
            shader,
            narrow,
            wide: Arc::new(OnceLock::new()),
        }
    }

    /// The downsample pipeline drawing into `format`.
    fn pipeline(
        gpu: PipelineDevice<'_>,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FLUI Mipmap Downsample Pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Whether the `Rgba16Float` pipeline has been built.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn has_wide_pipeline(&self) -> bool {
        self.wide.get().is_some()
    }

    /// Encodes mip levels `1..mip_level_count` for `texture` onto the frame's
    /// active [`crate::frame::encoder::FrameEncoder`] without an extra queue submission.
    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        texture: &wgpu::Texture,
        mip_level_count: u32,
    ) {
        if mip_level_count <= 1 {
            return;
        }
        let pipeline = match texture.format() {
            IMAGE_TEXTURE_FORMAT => &self.narrow,
            WIDE_IMAGE_TEXTURE_FORMAT => self.wide.get_or_init(|| {
                Self::pipeline(
                    PipelineDevice::ahead(device, None),
                    &self.pipeline_layout,
                    &self.shader,
                    WIDE_IMAGE_TEXTURE_FORMAT,
                )
            }),
            _ => {
                debug_assert!(
                    false,
                    "BUG: the image cache uploads only the image texture formats"
                );
                return;
            }
        };
        let views: Vec<wgpu::TextureView> = (0..mip_level_count)
            .map(|mip| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("FLUI Mip Level View"),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();

        for dst_mip in 1..(mip_level_count as usize) {
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Mipmap Level BindGroup"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&views[dst_mip - 1]),
                }],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Mipmap Downsample Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &views[dst_mip],
                    resolve_target: None,
                    depth_slice: None,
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
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
