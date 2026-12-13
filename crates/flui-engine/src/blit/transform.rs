//! Presentation blit that converts working-space pixels to the surface's
//! colour space (`surface::color::OutputTransform`), with one
//! [`TransformPipeline`] per swapchain format. The identity path in `blit.rs`
//! stays the path for plain sRGB surfaces.

use std::sync::Arc;

use wgpu::util::DeviceExt;

use super::{FullscreenVertex, PreparedCost, SurfaceBlitter};
use crate::error::Result;
use crate::surface::color::{OutputParams, OutputTransform};

/// One pipeline per swapchain format: the target format is baked into it, and
/// a recreated surface can land on another one.
pub(super) struct TransformPipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    vertex_buffer: wgpu::Buffer,
    params: wgpu::Buffer,
    /// 2-slot LRU cache of `(working_texture, bind_group)` matching
    /// `RetainedTarget` ping-ponging (eliminates per-frame `create_view` and
    /// `create_bind_group` on color-managed / HDR presentation blits).
    cached_bind_groups: [Option<(wgpu::Texture, wgpu::BindGroup)>; 2],
}

impl TransformPipeline {
    pub(super) fn clear_bind_group_cache(&mut self) {
        self.cached_bind_groups = [None, None];
    }
}

impl SurfaceBlitter {
    pub(super) fn transform_pipeline(
        &mut self,
        format: wgpu::TextureFormat,
        asked: super::Asked,
    ) -> &mut TransformPipeline {
        let device = &self.device;
        let gpu = super::creator(device, self.driver_cache.as_ref(), &self.demanded, asked);
        self.transform_pipelines.entry(format).or_insert_with(|| {
            tracing::debug!(?format, "Creating colour-converting presentation pipeline");
            let bind_group_layout =
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("Present Transform Bind Group Layout"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                    ],
                });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Present Transform Pipeline Layout"),
                bind_group_layouts: &[Some(&bind_group_layout)],
                immediate_size: 0,
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Present Transform Shader"),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                    crate::shaders::PRESENT_TRANSFORM,
                )),
            });
            let vertex_layout = wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<FullscreenVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: std::mem::size_of::<[f32; 2]>() as wgpu::BufferAddress,
                        shader_location: 1,
                    },
                ],
            };
            let pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Present Transform Pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(vertex_layout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        // Replace, as the identity blit: every surface texel
                        // is the converted working texel.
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
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Present Transform Nearest Sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Nearest,
                min_filter: wgpu::FilterMode::Nearest,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            });
            let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Present Transform Vertex Buffer"),
                contents: bytemuck::cast_slice(&FullscreenVertex::fullscreen_quad()),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Present Transform Params"),
                size: std::mem::size_of::<OutputParams>() as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            TransformPipeline {
                pipeline,
                bind_group_layout,
                sampler,
                vertex_buffer,
                params,
                cached_bind_groups: [None, None],
            }
        })
    }

    pub(super) fn encode_transform_blit(
        &mut self,
        working: &wgpu::Texture,
        surface_view: &wgpu::TextureView,
        surface_format: wgpu::TextureFormat,
        transform: OutputTransform,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        self.domain.poll()?;
        let permit = self.domain.reserve(PreparedCost {
            objects: 1,
            ..PreparedCost::default()
        })?;
        let queue = Arc::clone(self.domain.queue());
        let device = Arc::clone(&self.device);
        let blit = self.transform_pipeline(surface_format, super::Asked::ByFrame);
        // Written ahead of the frame's submission, and a frame has one blit.
        queue.write_buffer(
            &blit.params,
            0,
            bytemuck::bytes_of(&OutputParams::new(transform)),
        );
        let bind_group = if let Some((tex, bg)) = &blit.cached_bind_groups[0]
            && tex == working
        {
            bg.clone()
        } else if let Some((tex, bg)) = &blit.cached_bind_groups[1]
            && tex == working
        {
            let bg = bg.clone();
            blit.cached_bind_groups.swap(0, 1);
            bg
        } else {
            let working_view = working.create_view(&wgpu::TextureViewDescriptor::default());
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Present Transform Bind Group"),
                layout: &blit.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&working_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&blit.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: blit.params.as_entire_binding(),
                    },
                ],
            });
            blit.cached_bind_groups[1] = blit.cached_bind_groups[0].take();
            blit.cached_bind_groups[0] = Some((working.clone(), bg.clone()));
            bg
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Present Transform Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: surface_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&blit.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_vertex_buffer(0, blit.vertex_buffer.slice(..));
        pass.draw(0..6, 0..1);
        drop(pass);
        Ok(permit)
    }
}
