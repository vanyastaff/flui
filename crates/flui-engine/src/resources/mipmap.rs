//! GPU box-filter mipmap pyramid generator.
//!
//! One fullscreen downsample pipeline per image texture format, built with a
//! context's `PipelineLibrary` through the driver's pipeline cache (ADR-0420 §1)
//! and cloned into the painter's [`TextureCache`](super::texture_cache::TextureCache).
//! It generates mip levels `1..mip_level_count` on the GPU by averaging `2x2` taps
//! in premultiplied space and writing straight-alpha texels: `Rgba8Unorm`, and
//! `Rgba16Float` for an image wider than sRGB (ADR-0470 §3).

use super::texture_cache::{IMAGE_TEXTURE_FORMAT, WIDE_IMAGE_TEXTURE_FORMAT};

/// The image texture formats a generator downsamples, one pipeline each.
const IMAGE_FORMATS: [wgpu::TextureFormat; GpuMipmapGenerator::PIPELINES as usize] =
    [IMAGE_TEXTURE_FORMAT, WIDE_IMAGE_TEXTURE_FORMAT];

#[derive(Clone)]
pub(crate) struct GpuMipmapGenerator {
    layout: wgpu::BindGroupLayout,
    /// The downsample pipeline of each image texture format.
    pipelines: [(wgpu::TextureFormat, wgpu::RenderPipeline); IMAGE_FORMATS.len()],
}

impl GpuMipmapGenerator {
    /// The pipelines a generator builds: one per image texture format.
    pub(crate) const PIPELINES: u32 = 2;

    pub(crate) fn new(gpu: crate::pipelines::PipelineDevice<'_>) -> Self {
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
        let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Mipmap PipelineLayout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline_for = |format: wgpu::TextureFormat| {
            gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("FLUI Mipmap Downsample Pipeline"),
                layout: Some(&pipe_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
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
        };
        Self {
            layout,
            pipelines: IMAGE_FORMATS.map(|format| (format, pipeline_for(format))),
        }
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
        let Some((_, pipeline)) = self
            .pipelines
            .iter()
            .find(|(format, _)| *format == texture.format())
        else {
            debug_assert!(
                false,
                "BUG: the image cache uploads only the image texture formats"
            );
            return;
        };
        if mip_level_count <= 1 {
            return;
        }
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
