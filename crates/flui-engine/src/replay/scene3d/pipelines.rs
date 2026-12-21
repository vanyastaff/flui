//! AOT-precompiled 3D PBR, directional shadow, projective 2D card, and WBOIT
//! pipelines built once per target `TextureFormat`.

use crate::device::pipeline_device::PipelineDevice;

use super::{
    DEPTH_FORMAT, WBOIT_ACCUM_FORMAT, WBOIT_REVEAL_FORMAT,
    uniforms::{GpuVertex3d, MESH_INSTANCE_SIZE},
};

/// The PBR pipelines of one sample count: opaque instances with back faces
/// culled or drawn, and translucent instances into the WBOIT targets.
#[derive(Clone)]
pub(super) struct PbrPipelineSet {
    pub(super) cull: wgpu::RenderPipeline,
    pub(super) twosided: wgpu::RenderPipeline,
    /// `None` at 4x where a WBOIT target format cannot be multisampled and
    /// resolved: a scene with translucent instances then draws at 1x.
    pub(super) wboit: Option<wgpu::RenderPipeline>,
}

/// AOT-precompiled 3D PBR, shadow-map, projective 2D card, and WBOIT pipelines
/// for a specific `surface_format`.
#[derive(Clone)]
pub(crate) struct Scene3dPipelines {
    pub(super) shadow_bgl: wgpu::BindGroupLayout,
    pub(super) shadow_pipeline: wgpu::RenderPipeline,

    pub(super) pbr_scene_bgl: wgpu::BindGroupLayout,
    pub(super) pbr_material_bgl: wgpu::BindGroupLayout,
    /// `None` where the colour format cannot be multisampled and resolved 4x.
    pub(super) pbr_msaa4: Option<PbrPipelineSet>,
    pub(super) pbr_1x: PbrPipelineSet,

    pub(super) card_bgl: wgpu::BindGroupLayout,
    pub(super) card_opaque_cull: wgpu::RenderPipeline,
    pub(super) card_opaque_twosided: wgpu::RenderPipeline,
    pub(super) card_wboit_cull: wgpu::RenderPipeline,
    pub(super) card_wboit_twosided: wgpu::RenderPipeline,

    pub(super) wboit_resolve_bgl: wgpu::BindGroupLayout,
    pub(super) wboit_resolve_pipeline: wgpu::RenderPipeline,
}

/// The per-instance attributes of a `MeshInstance`: the model matrix at 4 to
/// 7, the normal matrix at 8 to 10, base colour, PBR factors and emissive at
/// 11 to 13. With the four per-vertex attributes that is 14 of the 16 vertex
/// attributes WebGPU and WebGL2 guarantee.
const PBR_INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 10] = wgpu::vertex_attr_array![
    4 => Float32x4,
    5 => Float32x4,
    6 => Float32x4,
    7 => Float32x4,
    8 => Float32x4,
    9 => Float32x4,
    10 => Float32x4,
    11 => Float32x4,
    12 => Float32x4,
    13 => Float32x4,
];

/// The shadow pass reads the model matrix alone.
const SHADOW_INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    4 => Float32x4,
    5 => Float32x4,
    6 => Float32x4,
    7 => Float32x4,
];

impl Scene3dPipelines {
    pub(crate) fn try_new(
        gpu: PipelineDevice<'_>,
        color_format: wgpu::TextureFormat,
    ) -> Option<Self> {
        let device = gpu.device();
        let format_flags = color_format
            .guaranteed_format_features(device.features())
            .flags;
        if !format_flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE) {
            return None;
        }
        let msaa4_resolve = wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4
            | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE;
        let supports_msaa4 = format_flags.contains(msaa4_resolve);
        let wboit_supports_msaa4 = [WBOIT_ACCUM_FORMAT, WBOIT_REVEAL_FORMAT]
            .iter()
            .all(|format| {
                format
                    .guaranteed_format_features(device.features())
                    .flags
                    .contains(msaa4_resolve)
            });

        let shadow_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex3d>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
            ],
        };
        let shadow_instance_layout = wgpu::VertexBufferLayout {
            array_stride: MESH_INSTANCE_SIZE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &SHADOW_INSTANCE_ATTRIBUTES,
        };
        let pbr_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex3d>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3,
                1 => Float32x3,
                2 => Float32x4,
                3 => Float32x2,
            ],
        };
        let pbr_instance_layout = wgpu::VertexBufferLayout {
            array_stride: MESH_INSTANCE_SIZE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &PBR_INSTANCE_ATTRIBUTES,
        };

        // 1. Directional Shadow Depth Pipeline (`1x Depth32Float`)
        let shadow_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Scene3d Shadow Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SCENE3D_SHADOW_DEPTH.into()),
        });
        let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Shadow BGL"),
            entries: &[dynamic_uniform_bgl_entry(0, wgpu::ShaderStages::VERTEX)],
        });
        let shadow_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Scene3d Shadow PL"),
            bind_group_layouts: &[Some(&shadow_bgl)],
            immediate_size: 0,
        });
        let shadow_pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FLUI Scene3d Shadow Pipeline"),
            layout: Some(&shadow_pl),
            vertex: wgpu::VertexState {
                module: &shadow_mod,
                entry_point: Some("vs_main"),
                buffers: &[Some(shadow_vertex_layout), Some(shadow_instance_layout)],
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
            cache: None,
        });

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
        let wboit_targets = [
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
        ];

        // 2. Cook-Torrance PBR Pipelines (`1x` and optional `MSAA 4x`)
        let pbr_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Scene3d PBR Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SCENE3D_PBR.into()),
        });
        let pbr_scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Scene BGL"),
            entries: &[
                dynamic_uniform_bgl_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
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
                // The split-sum DFG table and its clamping sampler (ADR-0435 §3).
                tex2d_bgl_entry(3, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let [range_map, range_params] =
            crate::resources::image_range::ImageRangeBinding::layout_entries();
        let pbr_material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Scene3d Material BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex2d_bgl_entry(1, true),
                tex2d_bgl_entry(2, true),
                range_map,
                range_params,
                tex2d_bgl_entry(5, true),
            ],
        });
        let pbr_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Scene3d PBR PL"),
            bind_group_layouts: &[Some(&pbr_scene_bgl), Some(&pbr_material_bgl)],
            immediate_size: 0,
        });

        let color_targets = [Some(wgpu::ColorTargetState {
            format: color_format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        // An opaque instance writes depth into the colour target; a
        // translucent one tests against that depth, writes none, and adds
        // into the WBOIT targets with back faces drawn.
        let build_pbr = |samples: u32, cull: Option<wgpu::Face>, wboit: bool| {
            gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(if wboit {
                    "FLUI Scene3d PBR WBOIT Pipeline"
                } else {
                    "FLUI Scene3d PBR Pipeline"
                }),
                layout: Some(&pbr_pl),
                vertex: wgpu::VertexState {
                    module: &pbr_mod,
                    entry_point: Some("vs_main"),
                    buffers: &[
                        Some(pbr_vertex_layout.clone()),
                        Some(pbr_instance_layout.clone()),
                    ],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &pbr_mod,
                    entry_point: Some(if wboit { "fs_wboit" } else { "fs_main" }),
                    targets: if wboit {
                        &wboit_targets
                    } else {
                        &color_targets
                    },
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
                    depth_write_enabled: Some(!wboit),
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
                cache: None,
            })
        };
        let build_pbr_set = |samples: u32, with_wboit: bool| PbrPipelineSet {
            cull: build_pbr(samples, Some(wgpu::Face::Back), false),
            twosided: build_pbr(samples, None, false),
            wboit: with_wboit.then(|| build_pbr(samples, None, true)),
        };

        let pbr_msaa4 = supports_msaa4.then(|| build_pbr_set(4, wboit_supports_msaa4));
        let pbr_1x = build_pbr_set(1, true);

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
                range_map,
                range_params,
            ],
        });
        let card_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Scene3d Card PL"),
            bind_group_layouts: &[Some(&card_bgl)],
            immediate_size: 0,
        });

        let build_card_opaque = |cull: Option<wgpu::Face>| {
            gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                cache: None,
            })
        };

        let build_card_wboit = |cull: Option<wgpu::Face>| {
            gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                    targets: &wboit_targets,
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
                cache: None,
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
        let wboit_resolve_pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
            cache: None,
        });

        Some(Self {
            shadow_bgl,
            shadow_pipeline,
            pbr_scene_bgl,
            pbr_material_bgl,
            pbr_msaa4,
            pbr_1x,
            card_bgl,
            card_opaque_cull,
            card_opaque_twosided,
            card_wboit_cull,
            card_wboit_twosided,
            wboit_resolve_bgl,
            wboit_resolve_pipeline,
        })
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

/// A uniform at a dynamic offset: one bind group over the frame buffer
/// serves every scene of every frame, each pass binding it at its scene's
/// region (ADR-0434).
fn dynamic_uniform_bgl_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: None,
        },
        count: None,
    }
}
