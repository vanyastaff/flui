//! 1D (`256x1`) and 3D (`dimension^3`) RGBA8 color lookup table filter passes.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable, cast_slice};
use flui_painting::paint::{ColorLut, ColorLutKind};

use crate::{
    pipelines::PipelineDevice,
    resources::{GpuResources, texture_pool::PooledTexture},
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Lut1dUniforms {
    preserve_alpha: u32,
    _pad: [u32; 3],
}
const _: () = assert!(std::mem::size_of::<Lut1dUniforms>() == 16);

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Lut3dUniforms {
    dimension: f32,
    _pad: [f32; 3],
}
const _: () = assert!(std::mem::size_of::<Lut3dUniforms>() == 16);

/// Cached GPU texture and view for an uploaded [`ColorLut`].
pub(crate) struct CachedLutGpu {
    pub(crate) _texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) is_3d: bool,
    pub(crate) dimension: u8,
    pub(crate) last_used_frame: u64,
}

/// Pre-compiled AOT pipelines for 1D and 3D LUT color grading.
#[derive(Clone)]
pub(crate) struct LutPipeline {
    pub(crate) pipeline_1d: wgpu::RenderPipeline,
    pub(crate) pipeline_3d: wgpu::RenderPipeline,
    pub(crate) layout_1d: wgpu::BindGroupLayout,
    pub(crate) layout_3d: wgpu::BindGroupLayout,
    pub(crate) sampler: wgpu::Sampler,
}

impl LutPipeline {
    pub(crate) fn new(gpu: PipelineDevice<'_>, surface_format: wgpu::TextureFormat) -> Self {
        let device = gpu.device();

        let make_layout = |label: &'static str, view_dimension: wgpu::TextureViewDimension| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: std::num::NonZeroU64::new(16),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            })
        };

        let layout_1d = make_layout("LUT 1D Bind Group Layout", wgpu::TextureViewDimension::D2);
        let layout_3d = make_layout("LUT 3D Bind Group Layout", wgpu::TextureViewDimension::D3);

        let build_pipeline =
            |label: &'static str, layout: &wgpu::BindGroupLayout, wgsl: &'static str| {
                let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(layout)],
                    immediate_size: 0,
                });
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(wgsl)),
                });
                gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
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
                            format: surface_format,
                            blend: Some(wgpu::BlendState::REPLACE),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: gpu.cache(),
                })
            };

        let pipeline_1d = build_pipeline("LUT 1D Pipeline", &layout_1d, crate::shaders::LUT_1D);
        let pipeline_3d = build_pipeline("LUT 3D Pipeline", &layout_3d, crate::shaders::LUT_3D);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("LUT Linear Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline_1d,
            pipeline_3d,
            layout_1d,
            layout_3d,
            sampler,
        }
    }
}

pub(crate) fn upload_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: &ColorLut,
    frame: u64,
) -> CachedLutGpu {
    match lut.kind() {
        ColorLutKind::Lut1d(bytes) => {
            let size = wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI 1D Color LUT"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes.as_slice(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(1024),
                    rows_per_image: Some(1),
                },
                size,
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            CachedLutGpu {
                _texture: texture,
                view,
                is_3d: false,
                dimension: 0,
                last_used_frame: frame,
            }
        }
        ColorLutKind::Lut3d { dimension, texels } => {
            let dim = u32::from(*dimension);
            let row_bytes = dim * 4;
            let padded_row_bytes = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let size = wgpu::Extent3d {
                width: dim,
                height: dim,
                depth_or_array_layers: dim,
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI 3D Color LUT"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            if padded_row_bytes == row_bytes {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    texels.as_ref(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes),
                        rows_per_image: Some(dim),
                    },
                    size,
                );
            } else {
                let mut staging = vec![0_u8; (padded_row_bytes * dim * dim) as usize];
                for z in 0..dim {
                    for y in 0..dim {
                        let src_off = ((z * dim + y) * row_bytes) as usize;
                        let dst_off = ((z * dim + y) * padded_row_bytes) as usize;
                        staging[dst_off..dst_off + row_bytes as usize]
                            .copy_from_slice(&texels[src_off..src_off + row_bytes as usize]);
                    }
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &staging,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded_row_bytes),
                        rows_per_image: Some(dim),
                    },
                    size,
                );
            }
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            });
            CachedLutGpu {
                _texture: texture,
                view,
                is_3d: true,
                dimension: *dimension,
                last_used_frame: frame,
            }
        }
    }
}

/// Disjoint GPU execution borrows for a LUT filter pass.
pub(crate) struct LutGpuEnv<'a> {
    pub resources: &'a mut GpuResources,
    pub device: &'a Arc<wgpu::Device>,
    pub queue: &'a Arc<wgpu::Queue>,
    pub encoder: &'a mut crate::frame::encoder::FrameEncoder,
}

pub(crate) fn apply_lut(
    lut: &ColorLut,
    source_tex: &PooledTexture,
    fb_dim: (u32, u32),
    surface_format: wgpu::TextureFormat,
    pipeline: &LutPipeline,
    env: LutGpuEnv<'_>,
) -> PooledTexture {
    let LutGpuEnv {
        resources,
        device,
        queue,
        encoder,
    } = env;
    let out_tex = resources
        .layer_texture_pool_mut()
        .acquire(fb_dim.0, fb_dim.1, surface_format);

    let (cached_lut, uniform_pool, profiler) = resources.lut_and_pools_mut(device, queue, lut);

    let uniform_slice = if cached_lut.is_3d {
        let u = Lut3dUniforms {
            dimension: f32::from(cached_lut.dimension),
            _pad: [0.0; 3],
        };
        uniform_pool.alloc(cast_slice(&[u]))
    } else {
        let u = Lut1dUniforms {
            preserve_alpha: 0,
            _pad: [0; 3],
        };
        uniform_pool.alloc(cast_slice(&[u]))
    };

    let (layout, render_pipeline, label) = if cached_lut.is_3d {
        (
            &pipeline.layout_3d,
            &pipeline.pipeline_3d,
            "FLUI 3D LUT Pass",
        )
    } else {
        (
            &pipeline.layout_1d,
            &pipeline.pipeline_1d,
            "FLUI 1D LUT Pass",
        )
    };

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source_tex.view()),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&cached_lut.view),
            },
        ],
    });

    let ts = profiler.pass_writes(label);
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: out_tex.view(),
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: ts,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(render_pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.draw(0..6, 0..1);

    out_tex
}
