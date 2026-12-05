//! Unified `RenderGraph` execution for `3D-in-2D` PBR scenes ([`Scene3d`]) and
//! `2D-in-3D` perspective `Mat4` card groups ([`SpatialScene2d`]).
//!
//! All render pipelines (`SCENE3D_SHADOW_DEPTH`, `SCENE3D_PBR`,
//! `SCENE3D_PROJECTIVE_CARD`, and `SCENE3D_WBOIT_RESOLVE`) are AOT-compiled at
//! [`PipelineSet`](crate::pipelines::set::PipelineSet) construction so zero
//! shader modules or pipelines are compiled during frame execution.

use std::{num::NonZeroU64, sync::Arc};

use bytemuck::{Pod, Zeroable, bytes_of};
use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::{BlendMode, Image},
    spatial3d::{
        Card2dContent, DirectionalLight3d, Mesh3d, ProjectedCard2d, Scene3d, SpatialScene2d,
        Surface2dSource, Vertex3d,
    },
};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

use crate::{
    error::Result,
    frame::RenderTarget,
    graph::{PassKind, RenderGraph, TransientTextureDesc},
    pipelines::{PipelineDevice, set::PipelineSet},
    record::{
        clip_table::ClipTable,
        command_ir::{DrawItem, LayerFilterChain, PendingOpacityLayer, ScissorRect, SealedSegment},
        instancing::TextureInstance,
    },
    replay::GpuReplay,
    resources::{GpuResources, texture_pool::PooledTexture},
};

const SHADOW_MAP_SIZE: u32 = 1024;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const WBOIT_ACCUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WBOIT_REVEAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuVertex3d {
    position: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 4],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShadowUniforms {
    light_view_proj: [f32; 16],
    model: [f32; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Scene3dUniforms {
    view_proj: [f32; 16],
    light_view_proj: [f32; 16],
    camera_pos: [f32; 4],
    env_sky: [f32; 4],
    env_ground: [f32; 4],
    light_dirs: [[f32; 4]; 4],
    light_colors: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance3dUniforms {
    model: [f32; 16],
    normal_col0: [f32; 4],
    normal_col1: [f32; 4],
    normal_col2: [f32; 4],
    base_color: [f32; 4],
    pbr_params: [f32; 4],
    emissive: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ProjectiveCardUniforms {
    mvp: [f32; 16],
    card_params: [f32; 4],
}

/// Self-contained 2D offscreen sub-recording produced at record time for a live
/// 2D `DisplayList` texture on a 3D PBR mesh or a `ProjectedCard2d`.
pub(crate) struct RecordedSubSurface {
    pub(crate) items: Vec<DrawItem>,
    pub(crate) final_segment: SealedSegment,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Prepared `3D-in-2D` or `2D-in-3D` operation stored in `DrawItem::Spatial`.
pub(crate) enum SpatialPayload {
    Scene3d {
        scene: Arc<Scene3d>,
        live_surfaces: Vec<Option<RecordedSubSurface>>,
    },
    Spatial2d {
        group: Arc<SpatialScene2d>,
        card_surfaces: Vec<Option<RecordedSubSurface>>,
    },
}

/// Ordered `DrawItem::Spatial` command recorded into `FramePainter::draw_order`.
pub(crate) struct SpatialOp {
    pub(crate) payload: SpatialPayload,
    /// Destination quad origin + X axis `[ox, oy, ax_x, ax_y]` in device pixels.
    pub(crate) origin_and_x: [f32; 4],
    /// Destination quad Y axis `[ay_x, ay_y]` in device pixels.
    pub(crate) axis_y: [f32; 2],
    /// Pixel dimensions `(width, height)` of the offscreen 3D viewport.
    pub(crate) viewport_px: (u32, u32),
    /// Logical `(width, height)` of `dst` for camera aspect/perspective calibration.
    pub(crate) logical_size: (f64, f64),
    pub(crate) scissor: ScissorRect,
    pub(crate) clip_table: ClipTable,
    pub(crate) clip_id: u32,
}

/// AOT-precompiled 3D PBR, shadow-map, projective 2D card, and WBOIT pipelines
/// for a specific `surface_format`.
pub(crate) struct Scene3dPipelines {
    pub(crate) shadow_bgl: wgpu::BindGroupLayout,
    pub(crate) shadow_pipeline: wgpu::RenderPipeline,

    pub(crate) pbr_scene_bgl: wgpu::BindGroupLayout,
    pub(crate) pbr_inst_bgl: wgpu::BindGroupLayout,
    pub(crate) pbr_msaa4_cull: wgpu::RenderPipeline,
    pub(crate) pbr_msaa4_twosided: wgpu::RenderPipeline,
    pub(crate) pbr_1x_cull: wgpu::RenderPipeline,
    pub(crate) pbr_1x_twosided: wgpu::RenderPipeline,
    pub(crate) pbr_msaa4_blend: wgpu::RenderPipeline,
    pub(crate) pbr_1x_blend: wgpu::RenderPipeline,

    pub(crate) card_bgl: wgpu::BindGroupLayout,
    pub(crate) card_opaque_cull: wgpu::RenderPipeline,
    pub(crate) card_opaque_twosided: wgpu::RenderPipeline,
    pub(crate) card_wboit_cull: wgpu::RenderPipeline,
    pub(crate) card_wboit_twosided: wgpu::RenderPipeline,

    pub(crate) wboit_resolve_bgl: wgpu::BindGroupLayout,
    pub(crate) wboit_resolve_pipeline: wgpu::RenderPipeline,
}

impl Scene3dPipelines {
    pub(crate) fn new(gpu: PipelineDevice<'_>, color_format: wgpu::TextureFormat) -> Self {
        let device = gpu.device();
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex3d>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Float32x3,
                2 => Float32x4,
                3 => Float32x2,
            ],
        };

        // 1. Directional Shadow Depth Pipeline (`1x Depth32Float`)
        let shadow_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Scene3d Shadow Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SCENE3D_SHADOW_DEPTH.into()),
        });
        let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Shadow BGL"),
            entries: &[uniform_bgl_entry(0, wgpu::ShaderStages::VERTEX)],
        });
        let shadow_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Scene3d Shadow PL"),
            bind_group_layouts: &[Some(&shadow_bgl)],
            immediate_size: 0,
        });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FLUI Scene3d Shadow Pipeline"),
            layout: Some(&shadow_pl),
            vertex: wgpu::VertexState {
                module: &shadow_mod,
                entry_point: Some("vs_main"),
                buffers: &[Some(vertex_layout.clone())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: gpu.cache(),
        });

        // 2. Cook-Torrance PBR Pipelines (`1x` and `MSAA 4x`)
        let pbr_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Scene3d PBR Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SCENE3D_PBR.into()),
        });
        let pbr_scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Scene BGL"),
            entries: &[
                uniform_bgl_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Depth,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let pbr_inst_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Instance BGL"),
            entries: &[
                uniform_bgl_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex2d_bgl_entry(2, true),
                tex2d_bgl_entry(3, true),
                tex2d_bgl_entry(4, true),
            ],
        });
        let pbr_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Scene3d PBR PL"),
            bind_group_layouts: &[Some(&pbr_scene_bgl), Some(&pbr_inst_bgl)],
            immediate_size: 0,
        });

        let build_pbr = |samples: u32, cull: Option<wgpu::Face>, blend: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("FLUI Scene3d PBR Pipeline"),
                layout: Some(&pbr_pl),
                vertex: wgpu::VertexState {
                    module: &pbr_mod,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(vertex_layout.clone())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &pbr_mod,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: cull,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(!blend),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: gpu.cache(),
            })
        };

        let pbr_msaa4_cull = build_pbr(4, Some(wgpu::Face::Back), false);
        let pbr_msaa4_twosided = build_pbr(4, None, false);
        let pbr_1x_cull = build_pbr(1, Some(wgpu::Face::Back), false);
        let pbr_1x_twosided = build_pbr(1, None, false);
        let pbr_msaa4_blend = build_pbr(4, None, true);
        let pbr_1x_blend = build_pbr(1, None, true);

        // 3. Projective 2D-in-3D Card Pipelines (Opaque Depth + WBOIT MRT)
        let card_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Scene3d Projective Card Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SCENE3D_PROJECTIVE_CARD.into()),
        });
        let card_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Card BGL"),
            entries: &[
                uniform_bgl_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex2d_bgl_entry(2, true),
            ],
        });
        let card_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Scene3d Card PL"),
            bind_group_layouts: &[Some(&card_bgl)],
            immediate_size: 0,
        });

        let build_card_opaque = |cull: Option<wgpu::Face>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("FLUI Projective Card Opaque Pipeline"),
                layout: Some(&card_pl),
                vertex: wgpu::VertexState {
                    module: &card_mod,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &card_mod,
                    entry_point: Some("fs_opaque"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: cull,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: gpu.cache(),
            })
        };

        let wboit_accum_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let wboit_reveal_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrc,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };

        let build_card_wboit = |cull: Option<wgpu::Face>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("FLUI Projective Card WBOIT Pipeline"),
                layout: Some(&card_pl),
                vertex: wgpu::VertexState {
                    module: &card_mod,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &card_mod,
                    entry_point: Some("fs_wboit"),
                    targets: &[
                        Some(wgpu::ColorTargetState {
                            format: WBOIT_ACCUM_FORMAT,
                            blend: Some(wboit_accum_blend),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                        Some(wgpu::ColorTargetState {
                            format: WBOIT_REVEAL_FORMAT,
                            blend: Some(wboit_reveal_blend),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                    ],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: cull,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: gpu.cache(),
            })
        };

        let card_opaque_cull = build_card_opaque(Some(wgpu::Face::Back));
        let card_opaque_twosided = build_card_opaque(None);
        let card_wboit_cull = build_card_wboit(Some(wgpu::Face::Back));
        let card_wboit_twosided = build_card_wboit(None);

        // 4. WBOIT Fullscreen Resolve Pipeline
        let wboit_res_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Scene3d WBOIT Resolve Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SCENE3D_WBOIT_RESOLVE.into()),
        });
        let wboit_resolve_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI WBOIT Resolve BGL"),
            entries: &[tex2d_bgl_entry(0, false), tex2d_bgl_entry(1, false)],
        });
        let wboit_res_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI WBOIT Resolve PL"),
            bind_group_layouts: &[Some(&wboit_resolve_bgl)],
            immediate_size: 0,
        });
        let wboit_resolve_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("FLUI WBOIT Resolve Pipeline"),
                layout: Some(&wboit_res_pl),
                vertex: wgpu::VertexState {
                    module: &wboit_res_mod,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &wboit_res_mod,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: gpu.cache(),
            });

        Self {
            shadow_bgl,
            shadow_pipeline,
            pbr_scene_bgl,
            pbr_inst_bgl,
            pbr_msaa4_cull,
            pbr_msaa4_twosided,
            pbr_1x_cull,
            pbr_1x_twosided,
            pbr_msaa4_blend,
            pbr_1x_blend,
            card_bgl,
            card_opaque_cull,
            card_opaque_twosided,
            card_wboit_cull,
            card_wboit_twosided,
            wboit_resolve_bgl,
            wboit_resolve_pipeline,
        }
    }
}

fn uniform_bgl_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tex2d_bgl_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable },
        },
        count: None,
    }
}

// ─── Persistent GPU Mesh Cache & Attachment Reuse ────────────────────────────

struct CachedGpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AttachmentKey {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    samples: u32,
}

struct CachedAttachment {
    key: AttachmentKey,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// Persistent 3D mesh buffer cache, fallback PBR textures, shadow-map target,
/// and reusable MSAA / Depth / WBOIT attachments owned by [`GpuResources`].
pub(crate) struct Scene3dResources {
    meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    white_view: wgpu::TextureView,
    default_mr_view: wgpu::TextureView,
    flat_normal_view: wgpu::TextureView,
    _fallback_textures: [wgpu::Texture; 3],
    shadow_view: wgpu::TextureView,
    _shadow_texture: wgpu::Texture,
    shadow_sampler: wgpu::Sampler,
    linear_repeat_sampler: wgpu::Sampler,
    msaa_color: Option<CachedAttachment>,
    depth_attachment: Option<CachedAttachment>,
    wboit_accum: Option<CachedAttachment>,
    wboit_reveal: Option<CachedAttachment>,
    graph: RenderGraph,
}

impl Scene3dResources {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let make_1x1 = |label: &'static str, px: [u8; 4]| -> (wgpu::Texture, wgpu::TextureView) {
            let size = wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            };
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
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
                    texture: &tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &px,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                size,
            );
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        let (white_tex, white_view) = make_1x1("FLUI 3D Fallback White", [255, 255, 255, 255]);
        let (mr_tex, default_mr_view) = make_1x1("FLUI 3D Fallback MR", [0, 255, 255, 255]);
        let (nrm_tex, flat_normal_view) = make_1x1("FLUI 3D Fallback Normal", [128, 128, 255, 255]);

        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FLUI Scene3d Shadow Map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI Scene3d Shadow Comparison Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let linear_repeat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI Scene3d Trilinear Repeat Sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        Self {
            meshes: FxHashMap::default(),
            white_view,
            default_mr_view,
            flat_normal_view,
            _fallback_textures: [white_tex, mr_tex, nrm_tex],
            shadow_view,
            _shadow_texture: shadow_texture,
            shadow_sampler,
            linear_repeat_sampler,
            msaa_color: None,
            depth_attachment: None,
            wboit_accum: None,
            wboit_reveal: None,
            graph: RenderGraph::new(),
        }
    }

    pub(crate) fn reclaim(&mut self) {
        self.meshes.clear();
        self.msaa_color = None;
        self.depth_attachment = None;
        self.wboit_accum = None;
        self.wboit_reveal = None;
    }

    fn ensure_mesh(&mut self, device: &wgpu::Device, mesh: &Mesh3d) -> &CachedGpuMesh {
        self.meshes.entry(mesh.id()).or_insert_with(|| {
            let gpu_verts: Vec<GpuVertex3d> = mesh
                .vertices()
                .iter()
                .map(
                    |&Vertex3d {
                         position,
                         normal,
                         tangent,
                         uv,
                     }| GpuVertex3d {
                        position,
                        normal,
                        tangent,
                        uv,
                    },
                )
                .collect();
            let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("FLUI Mesh3d Vertex Buffer"),
                contents: bytemuck::cast_slice(&gpu_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("FLUI Mesh3d Index Buffer"),
                contents: bytemuck::cast_slice(mesh.indices()),
                usage: wgpu::BufferUsages::INDEX,
            });
            CachedGpuMesh {
                vertex_buffer,
                index_buffer,
                index_count: mesh.indices().len() as u32,
            }
        })
    }

    fn ensure_attachment<'a>(
        slot: &'a mut Option<CachedAttachment>,
        device: &wgpu::Device,
        label: &'static str,
        key: AttachmentKey,
        bindable: bool,
    ) -> &'a wgpu::TextureView {
        if slot.as_ref().is_none_or(|c| c.key != key) {
            let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
            if bindable {
                usage |= wgpu::TextureUsages::TEXTURE_BINDING;
            }
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: key.width,
                    height: key.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: key.samples,
                dimension: wgpu::TextureDimension::D2,
                format: key.format,
                usage,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            *slot = Some(CachedAttachment {
                key,
                _texture: texture,
                view,
            });
        }
        &slot.as_ref().expect("attachment initialized above").view
    }
}

// ─── GpuReplay Execution of Scene3d and SpatialScene2d ───────────────────────

impl GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "GPU replay passes disjoint frame borrows into 3D/spatial execution"
    )]
    pub(crate) fn replay_spatial(
        &mut self,
        op: &mut SpatialOp,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let (vp_w, vp_h) = op.viewport_px;
        if vp_w == 0 || vp_h == 0 {
            return Ok(());
        }

        let resolved_1x = match &mut op.payload {
            SpatialPayload::Scene3d {
                scene,
                live_surfaces,
            } => self.render_scene_3d_to_transient(
                scene,
                live_surfaces,
                (vp_w, vp_h),
                op.logical_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            )?,
            SpatialPayload::Spatial2d {
                group,
                card_surfaces,
            } => self.render_spatial_2d_to_transient(
                group,
                card_surfaces,
                (vp_w, vp_h),
                op.logical_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            )?,
        };

        // Composite the resolved 1x premultiplied viewport into the 2D target under
        // the active `ClipTable` (`ClipRect`, `ClipRRect`, `ClipSuperellipse`, `ClipPath`).
        let owned_clip_bg = (!op.clip_table.is_unclipped_only()).then(|| {
            let clip_slice = resources.uniform_pool_mut().alloc_padded(
                op.clip_table.as_bytes(),
                crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
            );
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Spatial Composite Clip BG"),
                layout: &pipelines.clip_table_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: clip_slice.as_binding_resource(),
                }],
            })
        });
        let clip_bg = owned_clip_bg.unwrap_or_else(|| self.identity_clip_table_bind_group.clone());

        self.texture_batch.clear();
        let quad_inst = TextureInstance::with_uv_tint_f32(
            flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        )
        .with_quad(
            [op.origin_and_x[0], op.origin_and_x[1]],
            [op.origin_and_x[2], op.origin_and_x[3]],
            op.axis_y,
        )
        .with_clip_id(op.clip_id);
        let _ = self.texture_batch.add(quad_inst);
        self.flush_texture_batch_premultiplied_with_mode_and_clip(
            BlendMode::SrcOver,
            Some(&clip_bg),
            device,
            queue,
            pipelines,
            resources,
            viewport_size,
            encoder,
            target.view,
            resolved_1x.view(),
            wgpu::FilterMode::Linear,
            op.scissor,
        );
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "disjoint borrows of scene, live 2D sub-surfaces, pipelines, and GPU resources"
    )]
    fn render_scene_3d_to_transient(
        &mut self,
        scene: &Scene3d,
        live_surfaces: &mut [Option<RecordedSubSurface>],
        vp_px: (u32, u32),
        logical_size: (f64, f64),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<PooledTexture> {
        let (vp_w, vp_h) = vp_px;
        let samples = if scene.msaa_samples() >= 4 { 4 } else { 1 };
        let aspect = if logical_size.1 > 1e-4 {
            logical_size.0 / logical_size.1
        } else {
            f64::from(vp_w) / f64::from(vp_h)
        };

        // Step 1: Rasterize any live 2D `DisplayList` material textures first.
        let mut live_textures: Vec<Option<PooledTexture>> = Vec::with_capacity(live_surfaces.len());
        for slot in live_surfaces.iter_mut() {
            if let Some(sub) = slot.take() {
                let tex = self.rasterize_sub_surface(
                    sub,
                    surface_format,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                )?;
                live_textures.push(Some(tex));
            } else {
                live_textures.push(None);
            }
        }

        // Step 2: Declare and compile the 3D pass DAG in `RenderGraph` (`Shadow` -> `PBR MSAA`).
        let shadow_light = scene
            .lights()
            .iter()
            .enumerate()
            .find(|(_, l)| l.casts_shadows && l.intensity > 0.0);
        let has_shadow = shadow_light.is_some() && !scene.instances().is_empty();

        {
            let graph = &mut resources.scene3d_mut().graph;
            graph.reset();
            let out_tex = graph.import_texture("Scene3d Resolved Output", true);
            let mut live_graph_ids = Vec::with_capacity(live_textures.len());
            for lt in &live_textures {
                if let Some(t) = lt {
                    let id = graph.create_transient(
                        "Live 2D Material Surface",
                        TransientTextureDesc {
                            width: t.desc().width,
                            height: t.desc().height,
                            format: surface_format,
                            sample_count: 1,
                        },
                    );
                    graph.add_pass("Live 2D Surface Pass", PassKind::Render2d, |b| {
                        b.write_color(id, Some(wgpu::Color::TRANSPARENT));
                    });
                    live_graph_ids.push(Some(id));
                } else {
                    live_graph_ids.push(None);
                }
            }
            let shadow_id = has_shadow.then(|| {
                let sid = graph.create_transient(
                    "Directional Shadow Map",
                    TransientTextureDesc {
                        width: SHADOW_MAP_SIZE,
                        height: SHADOW_MAP_SIZE,
                        format: DEPTH_FORMAT,
                        sample_count: 1,
                    },
                );
                graph.add_pass("Scene3d Shadow Pass", PassKind::Render3d, |b| {
                    b.write_depth(sid, Some(1.0));
                });
                sid
            });
            let depth_id = graph.create_transient(
                "Scene3d Depth",
                TransientTextureDesc {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    sample_count: samples,
                },
            );
            if samples == 4 {
                let msaa_id = graph.create_transient(
                    "Scene3d MSAA 4x Color",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: surface_format,
                        sample_count: 4,
                    },
                );
                graph.add_pass("Scene3d PBR MSAA Pass", PassKind::Render3d, |b| {
                    for gid in live_graph_ids.iter().flatten() {
                        b.read(*gid);
                    }
                    if let Some(sid) = shadow_id {
                        b.read(sid);
                    }
                    b.write_msaa_color(msaa_id, out_tex, Some(wgpu::Color::TRANSPARENT));
                    b.write_depth(depth_id, Some(1.0));
                });
            } else {
                graph.add_pass("Scene3d PBR 1x Pass", PassKind::Render3d, |b| {
                    for gid in live_graph_ids.iter().flatten() {
                        b.read(*gid);
                    }
                    if let Some(sid) = shadow_id {
                        b.read(sid);
                    }
                    b.write_color(out_tex, Some(wgpu::Color::TRANSPARENT));
                    b.write_depth(depth_id, Some(1.0));
                });
            }
            let _ = graph.compile();
        }

        // Step 3: Ensure all mesh vertex/index buffers and image textures are resident.
        struct MaterialViews {
            base: Option<wgpu::TextureView>,
            is_live_premul: bool,
            metallic_roughness: Option<wgpu::TextureView>,
            normal: Option<wgpu::TextureView>,
        }
        let mut mat_views: Vec<MaterialViews> = Vec::with_capacity(scene.instances().len());
        for (idx, inst) in scene.instances().iter().enumerate() {
            let (base_view, is_live_premul) = match &inst.material.base_color_texture {
                Some(Surface2dSource::Image(img)) => {
                    let v = load_material_image(resources, img);
                    (v, false)
                }
                Some(Surface2dSource::DisplayList { .. }) => (
                    live_textures
                        .get(idx)
                        .and_then(Option::as_ref)
                        .map(|t| t.view().clone()),
                    true,
                ),
                _ => (None, false),
            };
            let mr_view = inst
                .material
                .metallic_roughness_texture
                .as_ref()
                .and_then(|img| load_material_image(resources, img));
            let nrm_view = inst
                .material
                .normal_texture
                .as_ref()
                .and_then(|img| load_material_image(resources, img));
            mat_views.push(MaterialViews {
                base: base_view,
                is_live_premul,
                metallic_roughness: mr_view,
                normal: nrm_view,
            });
        }

        for inst in scene.instances() {
            let _ = resources.scene3d_mut().ensure_mesh(device, &inst.mesh);
        }

        let light_vp = shadow_light.map_or_else(Matrix4::identity, |(_, l)| {
            compute_directional_shadow_vp(scene, l)
        });

        let pipes_3d = pipelines
            .scene3d
            .as_ref()
            .expect("Scene3dPipelines AOT-compiled in PipelineSet::new");

        resources.pass_profiler_mut().begin_batch();

        // Step 4: Execute Directional Shadow Pass (`Depth32Float`) when active.
        if has_shadow {
            let mut shadow_bgs = Vec::with_capacity(scene.instances().len());
            for inst in scene.instances() {
                let u = ShadowUniforms {
                    light_view_proj: light_vp.to_cols_array_f32(),
                    model: inst.transform.to_cols_array_f32(),
                };
                let slice = resources.uniform_pool_mut().alloc(bytes_of(&u));
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("FLUI Scene3d Shadow BG"),
                    layout: &pipes_3d.shadow_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: slice.as_binding_resource(),
                    }],
                });
                shadow_bgs.push((inst.mesh.id(), bg));
            }

            let (s3d, profiler) = resources.scene3d_and_profiler_mut();
            let shadow_view = s3d.shadow_view.clone();
            let ts = profiler.pass_writes("Scene3d Shadow Pass");
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Scene3d Shadow Pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: ts,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipes_3d.shadow_pipeline);
            for (mesh_id, bg) in &shadow_bgs {
                if let Some(gpu_mesh) = s3d.meshes.get(mesh_id) {
                    pass.set_bind_group(0, bg, &[]);
                    pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        gpu_mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(0..gpu_mesh.index_count, 0, 0..1);
                }
            }
        }

        // Step 5: Prepare Scene & Per-Instance PBR BindGroups.
        let vp_mat = scene.camera().view_projection_matrix(aspect);
        let eye = scene.camera().eye;
        let env = scene.environment();
        let mut light_dirs = [[0.0_f32; 4]; 4];
        let mut light_colors = [[0.0_f32; 4]; 4];
        let active_lights = scene.lights().len().min(4);
        for (i, l) in scene.lights().iter().take(4).enumerate() {
            let [dx, dy, dz] = l.direction;
            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-6);
            let uses_shadow = if shadow_light.is_some_and(|(si, _)| si == i) {
                1.0
            } else {
                0.0
            };
            light_dirs[i] = [-dx / len, -dy / len, -dz / len, uses_shadow];
            light_colors[i] = [
                l.color[0] * l.intensity,
                l.color[1] * l.intensity,
                l.color[2] * l.intensity,
                0.0,
            ];
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "camera eye uploaded as f32"
        )]
        let scene_u = Scene3dUniforms {
            view_proj: vp_mat.to_cols_array_f32(),
            light_view_proj: light_vp.to_cols_array_f32(),
            camera_pos: [eye[0] as f32, eye[1] as f32, eye[2] as f32, 1.0],
            env_sky: [
                env.sky_color[0] * env.intensity,
                env.sky_color[1] * env.intensity,
                env.sky_color[2] * env.intensity,
                if has_shadow { 1.0 } else { 0.0 },
            ],
            env_ground: [
                env.ground_color[0] * env.intensity,
                env.ground_color[1] * env.intensity,
                env.ground_color[2] * env.intensity,
                active_lights as f32,
            ],
            light_dirs,
            light_colors,
        };
        let scene_slice = resources.uniform_pool_mut().alloc(bytes_of(&scene_u));
        let scene_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FLUI Scene3d Scene BG"),
            layout: &pipes_3d.pbr_scene_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_slice.as_binding_resource(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&resources.scene3d().shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&resources.scene3d().shadow_sampler),
                },
            ],
        });

        let white_fallback = resources.scene3d().white_view.clone();
        let mr_fallback = resources.scene3d().default_mr_view.clone();
        let nrm_fallback = resources.scene3d().flat_normal_view.clone();
        let mat_sampler = resources.scene3d().linear_repeat_sampler.clone();

        let mut opaque_draws = Vec::new();
        let mut blend_draws = Vec::new();

        for (idx, inst) in scene.instances().iter().enumerate() {
            let MaterialViews {
                base: ref base_v,
                is_live_premul,
                metallic_roughness: ref mr_v,
                normal: ref nrm_v,
            } = mat_views[idx];
            let normal_cols = normal_matrix_cols(&inst.transform);
            let base_tex_mode = if is_live_premul {
                2.0
            } else if base_v.is_some() {
                1.0
            } else {
                0.0
            };
            let inst_u = Instance3dUniforms {
                model: inst.transform.to_cols_array_f32(),
                normal_col0: normal_cols[0],
                normal_col1: normal_cols[1],
                normal_col2: normal_cols[2],
                base_color: inst.material.base_color,
                pbr_params: [
                    inst.material.metallic,
                    inst.material.roughness,
                    if nrm_v.is_some() { 1.0 } else { 0.0 },
                    base_tex_mode,
                ],
                emissive: [
                    inst.material.emissive[0],
                    inst.material.emissive[1],
                    inst.material.emissive[2],
                    if mr_v.is_some() { 1.0 } else { 0.0 },
                ],
            };
            let inst_slice = resources.uniform_pool_mut().alloc(bytes_of(&inst_u));
            let inst_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d Instance BG"),
                layout: &pipes_3d.pbr_inst_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: inst_slice.as_binding_resource(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&mat_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(
                            base_v.as_ref().unwrap_or(&white_fallback),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(
                            mr_v.as_ref().unwrap_or(&mr_fallback),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(
                            nrm_v.as_ref().unwrap_or(&nrm_fallback),
                        ),
                    },
                ],
            });
            if inst.material.alpha_blend || inst.material.base_color[3] < 0.999 {
                let c = inst.transform.transform_point3([0.0, 0.0, 0.0]);
                let d2 =
                    (c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2);
                blend_draws.push((d2, inst.mesh.id(), inst_bg));
            } else {
                opaque_draws.push((inst.mesh.id(), inst.material.double_sided, inst_bg));
            }
        }
        // Back-to-front sort for translucent PBR meshes.
        blend_draws.sort_by(|a, b| b.0.total_cmp(&a.0));

        // Step 6: Acquire output `1x` PooledTexture + MSAA/Depth attachments and execute PBR pass.
        let resolved = resources
            .layer_texture_pool_mut()
            .acquire(vp_w, vp_h, surface_format);
        let clear = scene.clear_color().to_rgba_f32_array();
        let clear_wgpu = wgpu::Color {
            r: f64::from(clear[0] * clear[3]),
            g: f64::from(clear[1] * clear[3]),
            b: f64::from(clear[2] * clear[3]),
            a: f64::from(clear[3]),
        };

        {
            let (s3d, profiler) = resources.scene3d_and_profiler_mut();
            let ts = profiler.pass_writes("Scene3d PBR Pass");
            let depth_view = Scene3dResources::ensure_attachment(
                &mut s3d.depth_attachment,
                device,
                "FLUI Scene3d Depth Attachment",
                AttachmentKey {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    samples,
                },
                false,
            )
            .clone();
            let msaa_view = (samples == 4).then(|| {
                Scene3dResources::ensure_attachment(
                    &mut s3d.msaa_color,
                    device,
                    "FLUI Scene3d MSAA 4x Attachment",
                    AttachmentKey {
                        width: vp_w,
                        height: vp_h,
                        format: surface_format,
                        samples: 4,
                    },
                    false,
                )
                .clone()
            });

            let color_att = if let Some(ref mv) = msaa_view {
                wgpu::RenderPassColorAttachment {
                    view: mv,
                    resolve_target: Some(resolved.view()),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_wgpu),
                        // TBDR optimization: MSAA sample buffer is discarded after resolving to `resolved`!
                        store: wgpu::StoreOp::Discard,
                    },
                }
            } else {
                wgpu::RenderPassColorAttachment {
                    view: resolved.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_wgpu),
                        store: wgpu::StoreOp::Store,
                    },
                }
            };

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Scene3d PBR Pass"),
                color_attachments: &[Some(color_att)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        // TBDR optimization: transient depth attachment is discarded on tile flush!
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: ts,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            pass.set_bind_group(0, &scene_bg, &[]);
            for (mesh_id, double_sided, bg) in &opaque_draws {
                if let Some(gpu_mesh) = s3d.meshes.get(mesh_id) {
                    let pipe = match (samples, *double_sided) {
                        (4, false) => &pipes_3d.pbr_msaa4_cull,
                        (4, true) => &pipes_3d.pbr_msaa4_twosided,
                        (_, false) => &pipes_3d.pbr_1x_cull,
                        (_, true) => &pipes_3d.pbr_1x_twosided,
                    };
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(1, bg, &[]);
                    pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(
                        gpu_mesh.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(0..gpu_mesh.index_count, 0, 0..1);
                }
            }

            if !blend_draws.is_empty() {
                let blend_pipe = if samples == 4 {
                    &pipes_3d.pbr_msaa4_blend
                } else {
                    &pipes_3d.pbr_1x_blend
                };
                pass.set_pipeline(blend_pipe);
                for (_, mesh_id, bg) in &blend_draws {
                    if let Some(gpu_mesh) = s3d.meshes.get(mesh_id) {
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            gpu_mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..gpu_mesh.index_count, 0, 0..1);
                    }
                }
            }
        }

        resources.pass_profiler_mut().resolve_into(encoder);
        Ok(resolved)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "disjoint borrows of spatial 2D card group, sub-surfaces, pipelines, and GPU resources"
    )]
    fn render_spatial_2d_to_transient(
        &mut self,
        group: &SpatialScene2d,
        card_surfaces: &mut [Option<RecordedSubSurface>],
        vp_px: (u32, u32),
        logical_size: (f64, f64),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<PooledTexture> {
        let (vp_w, vp_h) = vp_px;
        let aspect = if logical_size.1 > 1e-4 {
            logical_size.0 / logical_size.1
        } else {
            f64::from(vp_w) / f64::from(vp_h)
        };
        let cam = group.effective_camera(logical_size.1.max(1.0));
        let vp_mat = cam.view_projection_matrix(aspect);

        // Step 1: Rasterize all 2D `Picture` / `custom_shader` cards into transient textures.
        let mut rendered_cards: Vec<Option<PooledTexture>> =
            Vec::with_capacity(card_surfaces.len());
        for slot in card_surfaces.iter_mut() {
            if let Some(sub) = slot.take() {
                let tex = self.rasterize_sub_surface(
                    sub,
                    surface_format,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                )?;
                rendered_cards.push(Some(tex));
            } else {
                rendered_cards.push(None);
            }
        }

        // Step 2: Build card bind groups and classify into Opaque (Z-write) vs Translucent (WBOIT).
        let pipes_3d = pipelines
            .scene3d
            .as_ref()
            .expect("Scene3dPipelines AOT-compiled in PipelineSet::new");
        let card_sampler = self.default_sampler.clone();
        let white_fallback = resources.scene3d().white_view.clone();

        let mut opaque_cards = Vec::new();
        let mut wboit_cards = Vec::new();

        for (idx, card) in group.cards().iter().enumerate() {
            let (tex_view, is_premul) = if let Some(ref pooled) = rendered_cards[idx] {
                (pooled.view().clone(), 1.0_f32)
            } else if let Card2dContent::Image(ref img) = card.content {
                let v =
                    load_material_image(resources, img).unwrap_or_else(|| white_fallback.clone());
                (v, 0.0_f32)
            } else {
                (white_fallback.clone(), 1.0_f32)
            };

            let mvp = vp_mat * card.transform;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "card extents narrowed to f32 for GPU"
            )]
            let card_u = ProjectiveCardUniforms {
                mvp: mvp.to_cols_array_f32(),
                card_params: [
                    (card.width * 0.5) as f32,
                    (card.height * 0.5) as f32,
                    card.opacity,
                    is_premul,
                ],
            };
            let slice = resources.uniform_pool_mut().alloc(bytes_of(&card_u));
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Projective Card BG"),
                layout: &pipes_3d.card_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: slice.as_binding_resource(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&card_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&tex_view),
                    },
                ],
            });
            if group.uses_wboit() && card.opacity < 0.999 {
                wboit_cards.push((card.double_sided, bg));
            } else {
                opaque_cards.push((card.double_sided, bg));
            }
        }

        let has_wboit = !wboit_cards.is_empty();

        // Step 3: Compile declarative `RenderGraph` (`Opaque Z-Buffer` -> `WBOIT Accum` -> `WBOIT Resolve`).
        {
            let graph = &mut resources.scene3d_mut().graph;
            graph.reset();
            let out_tex = graph.import_texture("Spatial2d Output", true);
            let depth_id = graph.create_transient(
                "Spatial2d Depth32Float",
                TransientTextureDesc {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    sample_count: 1,
                },
            );
            graph.add_pass("Spatial2d Opaque Depth Pass", PassKind::Render3d, |b| {
                b.write_color(out_tex, Some(wgpu::Color::TRANSPARENT));
                b.write_depth(depth_id, Some(1.0));
            });
            if has_wboit {
                let accum_id = graph.create_transient(
                    "WBOIT Accum Rgba16Float",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_ACCUM_FORMAT,
                        sample_count: 1,
                    },
                );
                let reveal_id = graph.create_transient(
                    "WBOIT Reveal R8Unorm",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_REVEAL_FORMAT,
                        sample_count: 1,
                    },
                );
                graph.add_pass("Spatial2d WBOIT Accum Pass", PassKind::Render3d, |b| {
                    b.write_color(accum_id, Some(wgpu::Color::TRANSPARENT));
                    b.write_color(
                        reveal_id,
                        Some(wgpu::Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        }),
                    );
                });
                graph.add_pass("Spatial2d WBOIT Resolve Pass", PassKind::Composite, |b| {
                    b.read(accum_id);
                    b.read(reveal_id);
                    b.write_color(out_tex, None);
                });
            }
            let _ = graph.compile();
        }

        let resolved = resources
            .layer_texture_pool_mut()
            .acquire(vp_w, vp_h, surface_format);

        resources.pass_profiler_mut().begin_batch();

        // Step 4: Opaque / Z-writing Projective 2D Cards Pass (`Depth32Float`).
        let depth_store = if has_wboit {
            wgpu::StoreOp::Store
        } else {
            wgpu::StoreOp::Discard
        };
        let depth_view = {
            let s3d = resources.scene3d_mut();
            Scene3dResources::ensure_attachment(
                &mut s3d.depth_attachment,
                device,
                "FLUI Spatial2d Depth Attachment",
                AttachmentKey {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    samples: 1,
                },
                false,
            )
            .clone()
        };
        let ts_opaque = resources
            .pass_profiler_mut()
            .pass_writes("Spatial2d Opaque Depth Pass");

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Spatial2d Opaque Depth Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: resolved.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: depth_store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: ts_opaque,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (double_sided, bg) in &opaque_cards {
                pass.set_pipeline(if *double_sided {
                    &pipes_3d.card_opaque_twosided
                } else {
                    &pipes_3d.card_opaque_cull
                });
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..6, 0..1);
            }
        }

        // Step 5: Weighted Blended OIT Accumulation + Resolve Passes.
        if has_wboit {
            let (accum_view, reveal_view) = {
                let s3d = resources.scene3d_mut();
                let av = Scene3dResources::ensure_attachment(
                    &mut s3d.wboit_accum,
                    device,
                    "FLUI WBOIT Accum Attachment",
                    AttachmentKey {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_ACCUM_FORMAT,
                        samples: 1,
                    },
                    true,
                )
                .clone();
                let rv = Scene3dResources::ensure_attachment(
                    &mut s3d.wboit_reveal,
                    device,
                    "FLUI WBOIT Reveal Attachment",
                    AttachmentKey {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_REVEAL_FORMAT,
                        samples: 1,
                    },
                    true,
                )
                .clone();
                (av, rv)
            };

            let ts_accum = resources
                .pass_profiler_mut()
                .pass_writes("Spatial2d WBOIT Accum Pass");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FLUI Spatial2d WBOIT Accum Pass"),
                    color_attachments: &[
                        Some(wgpu::RenderPassColorAttachment {
                            view: &accum_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                        Some(wgpu::RenderPassColorAttachment {
                            view: &reveal_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 1.0,
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                    ],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: ts_accum,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                for (double_sided, bg) in &wboit_cards {
                    pass.set_pipeline(if *double_sided {
                        &pipes_3d.card_wboit_twosided
                    } else {
                        &pipes_3d.card_wboit_cull
                    });
                    pass.set_bind_group(0, bg, &[]);
                    pass.draw(0..6, 0..1);
                }
            }

            let resolve_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI WBOIT Resolve BG"),
                layout: &pipes_3d.wboit_resolve_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&accum_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&reveal_view),
                    },
                ],
            });
            let ts_res = resources
                .pass_profiler_mut()
                .pass_writes("Spatial2d WBOIT Resolve Pass");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FLUI Spatial2d WBOIT Resolve Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: resolved.view(),
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: ts_res,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipes_3d.wboit_resolve_pipeline);
                pass.set_bind_group(0, &resolve_bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        resources.pass_profiler_mut().resolve_into(encoder);
        Ok(resolved)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "replays a self-contained 2D DisplayList sub-surface into a PooledTexture"
    )]
    fn rasterize_sub_surface(
        &mut self,
        sub: RecordedSubSurface,
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<PooledTexture> {
        let dim = (sub.width.max(1), sub.height.max(1));
        let prev_origin = std::mem::take(&mut self.attachment_origin);
        let prev_size = std::mem::replace(&mut self.uniform_size, dim);
        let prev_bg = self.viewport_bind_group.clone();

        let mut layer = PendingOpacityLayer {
            items: sub.items,
            final_segment: sub.final_segment,
            opacity: 1.0,
            tint_rgb: [1.0; 3],
            bounds: flui_foundation::geometry::Rect::from_xywh(
                0.0,
                0.0,
                f64::from(dim.0),
                f64::from(dim.1),
            ),
            blend: BlendMode::SrcOver,
            filters: LayerFilterChain::default(),
            composite_clip: None,
        };
        let out = self.render_layer_to_offscreen(
            &mut layer,
            dim,
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            encoder,
        );
        self.attachment_origin = prev_origin;
        self.uniform_size = prev_size;
        self.viewport_bind_group = prev_bg;
        out
    }
}

fn load_material_image(resources: &mut GpuResources, image: &Image) -> Option<wgpu::TextureView> {
    resources
        .texture_cache_mut()
        .load_image_with_options(image, true)
        .ok()
        .map(|cached| cached.view.clone())
}

fn normal_matrix_cols(model: &Matrix4) -> [[f32; 4]; 3] {
    if let Some(inv) = model.try_inverse() {
        let t = inv.transpose().to_cols_array_f32();
        [
            [t[0], t[1], t[2], 0.0],
            [t[4], t[5], t[6], 0.0],
            [t[8], t[9], t[10], 0.0],
        ]
    } else {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]
    }
}

fn compute_directional_shadow_vp(scene: &Scene3d, light: &DirectionalLight3d) -> Matrix4 {
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for inst in scene.instances() {
        let (lmin, lmax) = inst.mesh.bounds();
        for &lx in &[lmin[0], lmax[0]] {
            for &ly in &[lmin[1], lmax[1]] {
                for &lz in &[lmin[2], lmax[2]] {
                    let w = inst.transform.transform_point3([
                        f64::from(lx),
                        f64::from(ly),
                        f64::from(lz),
                    ]);
                    for k in 0..3 {
                        bmin[k] = bmin[k].min(w[k]);
                        bmax[k] = bmax[k].max(w[k]);
                    }
                }
            }
        }
    }
    if !bmin[0].is_finite() {
        return Matrix4::identity();
    }
    let center = [
        f64::midpoint(bmin[0], bmax[0]),
        f64::midpoint(bmin[1], bmax[1]),
        f64::midpoint(bmin[2], bmax[2]),
    ];
    let dx = bmax[0] - bmin[0];
    let dy = bmax[1] - bmin[1];
    let dz = bmax[2] - bmin[2];
    let radius = (0.5 * (dx * dx + dy * dy + dz * dz).sqrt()).max(1.0);

    let [ldx, ldy, ldz] = [
        f64::from(light.direction[0]),
        f64::from(light.direction[1]),
        f64::from(light.direction[2]),
    ];
    let llen = (ldx * ldx + ldy * ldy + ldz * ldz).sqrt().max(1e-6);
    let dir = [ldx / llen, ldy / llen, ldz / llen];
    let eye = [
        center[0] - dir[0] * radius * 2.5,
        center[1] - dir[1] * radius * 2.5,
        center[2] - dir[2] * radius * 2.5,
    ];
    let up = if dir[1].abs() < 0.98 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let view = Matrix4::look_at_rh(eye, center, up);
    let proj =
        Matrix4::orthographic_rh(-radius, radius, -radius, radius, radius * 0.1, radius * 5.0);
    proj * view
}

/// Records `DrawOp::Spatial` on [`crate::painter::FramePainter`], pre-recording
/// any live 2D `DisplayList` textures or `ProjectedCard2d` pictures (and custom
/// `FragmentShader` overlays) into self-contained [`RecordedSubSurface`]s.
pub(crate) fn record_spatial_draw(
    painter: &mut crate::painter::FramePainter,
    dst: flui_foundation::geometry::Rect<f64>,
    spatial: &flui_painting::SpatialPlacement,
) {
    if !dst.left().is_finite()
        || !dst.top().is_finite()
        || !dst.width().is_finite()
        || !dst.height().is_finite()
        || dst.width() <= 0.0
        || dst.height() <= 0.0
    {
        return;
    }

    let ctm = painter.current_transform_matrix();
    let p00 = ctm.transform_point(dst.left(), dst.top());
    let p10 = ctm.transform_point(dst.right(), dst.top());
    let p01 = ctm.transform_point(dst.left(), dst.bottom());
    let axis_x = [p10.0 - p00.0, p10.1 - p00.1];
    let axis_y = [p01.0 - p00.0, p01.1 - p00.1];
    let px_w = axis_x[0].hypot(axis_x[1]).round().clamp(1.0, 4096.0) as u32;
    let px_h = axis_y[0].hypot(axis_y[1]).round().clamp(1.0, 4096.0) as u32;

    #[expect(
        clippy::cast_possible_truncation,
        reason = "validated finite device quad coordinates"
    )]
    let origin_and_x = [
        p00.0 as f32,
        p00.1 as f32,
        axis_x[0] as f32,
        axis_x[1] as f32,
    ];
    #[expect(
        clippy::cast_possible_truncation,
        reason = "validated finite device quad coordinates"
    )]
    let axis_y_f32 = [axis_y[0] as f32, axis_y[1] as f32];

    let payload = match spatial {
        flui_painting::SpatialPlacement::Scene3d(scene) => {
            if !scene.is_finite() {
                return;
            }
            let mut live_surfaces = Vec::with_capacity(scene.instances().len());
            for inst in scene.instances() {
                let sub = match &inst.material.base_color_texture {
                    Some(Surface2dSource::DisplayList {
                        list,
                        width,
                        height,
                        background,
                    }) => Some(painter.record_isolated_2d_surface(
                        list,
                        (*width).clamp(1, 4096),
                        (*height).clamp(1, 4096),
                        *background,
                        None,
                    )),
                    _ => None,
                };
                live_surfaces.push(sub);
            }
            SpatialPayload::Scene3d {
                scene: Arc::clone(scene),
                live_surfaces,
            }
        }
        flui_painting::SpatialPlacement::Spatial2d(group) => {
            if !group.is_finite() || group.cards().is_empty() {
                return;
            }
            let scale_x = (f64::from(px_w) / dst.width()).clamp(0.25, 8.0);
            let scale_y = (f64::from(px_h) / dst.height()).clamp(0.25, 8.0);
            let mut card_surfaces = Vec::with_capacity(group.cards().len());
            for card in group.cards() {
                let sub = record_card_2d_surface(painter, card, scale_x, scale_y);
                card_surfaces.push(sub);
            }
            SpatialPayload::Spatial2d {
                group: Arc::clone(group),
                card_surfaces,
            }
        }
    };

    painter.emit_spatial_op(SpatialOp {
        payload,
        origin_and_x,
        axis_y: axis_y_f32,
        viewport_px: (px_w, px_h),
        logical_size: (dst.width(), dst.height()),
        scissor: None,
        clip_table: ClipTable::default(),
        clip_id: 0,
    });
}

fn record_card_2d_surface(
    painter: &mut crate::painter::FramePainter,
    card: &ProjectedCard2d,
    scale_x: f64,
    scale_y: f64,
) -> Option<RecordedSubSurface> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let cw = (card.width * scale_x).round().clamp(1.0, 4096.0) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let ch = (card.height * scale_y).round().clamp(1.0, 4096.0) as u32;

    match (&card.content, &card.custom_shader) {
        (Card2dContent::Picture { list, background }, custom_shader) => Some(
            painter.record_isolated_2d_surface(list, cw, ch, *background, custom_shader.as_ref()),
        ),
        (Card2dContent::Image(img), Some(shader)) => {
            let mut c = flui_painting::Canvas::new();
            c.draw_image(
                img.clone(),
                flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, card.width, card.height),
                None,
            );
            let dl = c.finish();
            Some(painter.record_isolated_2d_surface(
                &dl,
                cw,
                ch,
                flui_painting::styling::Color::TRANSPARENT,
                Some(shader),
            ))
        }
        _ => None,
    }
}
