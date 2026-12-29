//! The pipelines of 3D scenes and 2D cards for one target `TextureFormat`, by the pass that draws
//! with them: the shadows, the meshes, the cards and the WBOIT composite.

use smallvec::{SmallVec, smallvec};

use crate::{
    device::{
        pipeline_descriptor::{PipelineDescriptor, Stage},
        pipeline_device::PipelineDevice,
        pipeline_table::GroupLayout,
    },
    resources::{image_range::ImageRangeBinding, mipmap::premultiplied_pipeline},
};

use super::{
    DEPTH_FORMAT, WBOIT_ACCUM_FORMAT, WBOIT_WEIGHT_FORMAT,
    uniforms::{CARD_INSTANCE_SIZE, GpuVertex3d, MESH_INSTANCE_SIZE},
};

/// The pipelines of every pass of a scene.
#[derive(Clone)]
pub(crate) struct Scene3dPipelines {
    pub(super) shadow: ShadowPipeline,
    pub(super) meshes: MeshPipelines,
    pub(super) cards: CardPipelines,
    pub(super) composite: CompositePipeline,
    /// Averages a level of a live surface from the one before it.
    pub(super) surface_levels: wgpu::RenderPipeline,
}

impl Scene3dPipelines {
    /// The textures the fragment stage of a mesh reads: the shadow atlas, the DFG table and the
    /// environment of the scene, the five maps of its material and the gain map of its base colour.
    pub(crate) const SAMPLED_TEXTURES: u32 = 9;

    /// The pipelines over targets of `color_format`, or `None` where the device cannot blend into
    /// it.
    pub(crate) fn try_new(
        gpu: PipelineDevice<'_>,
        color_format: wgpu::TextureFormat,
    ) -> Option<Self> {
        let features = color_format.guaranteed_format_features(gpu.device().features());
        if !features
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
        {
            return None;
        }
        Some(Self {
            shadow: ShadowPipeline::new(gpu),
            meshes: MeshPipelines::new(gpu, color_format),
            cards: CardPipelines::new(gpu, color_format),
            composite: CompositePipeline::new(gpu, color_format),
            surface_levels: premultiplied_pipeline(gpu, color_format),
        })
    }
}

/// One pipeline for each sidedness of what a pass draws.
#[derive(Clone)]
pub(super) struct SidedPipelines {
    /// Back faces are culled.
    single: wgpu::RenderPipeline,
    /// Back faces are drawn.
    double: wgpu::RenderPipeline,
}

impl SidedPipelines {
    /// The two `build` answers for the faces each culls.
    fn new(build: impl Fn(Option<wgpu::Face>) -> wgpu::RenderPipeline) -> Self {
        Self {
            single: build(Some(wgpu::Face::Back)),
            double: build(None),
        }
    }

    /// The pipeline of something with one side or two.
    pub(super) fn of(&self, double_sided: bool) -> &wgpu::RenderPipeline {
        if double_sided {
            &self.double
        } else {
            &self.single
        }
    }
}

/// Depths from a light, one sample, into a shadow atlas.
#[derive(Clone)]
pub(super) struct ShadowPipeline {
    pub(super) group: GroupLayout,
    pub(super) pipelines: SidedPipelines,
}

impl ShadowPipeline {
    fn new(gpu: PipelineDevice<'_>) -> Self {
        let shader = gpu.shader(
            "FLUI Scene3d Shadow Shader",
            crate::shaders::SCENE3D_SHADOW_DEPTH,
        );
        let group = gpu.bind_group_layout(
            "FLUI Scene3d Shadow BGL",
            &[uniform_at_offset(0, wgpu::ShaderStages::VERTEX)],
        );
        let layout = gpu.pipeline_layout("FLUI Scene3d Shadow PL", &[Some(&group)]);
        let pipelines = SidedPipelines::new(|cull| {
            gpu.render_pipeline(
                &layout,
                &PipelineDescriptor {
                    label: "FLUI Scene3d Shadow Pipeline",
                    vertex: Stage::new(&shader, "vs_main"),
                    buffers: &[
                        Some(vertices(&wgpu::vertex_attr_array![0 => Float32x3])),
                        Some(instances(&SHADOW_INSTANCE_ATTRIBUTES)),
                    ],
                    fragment: None,
                    primitive: triangles(cull),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        bias: wgpu::DepthBiasState {
                            constant: 2,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        },
                        ..depth(true)
                    }),
                    multisample: wgpu::MultisampleState::default(),
                },
            )
        });
        Self { group, pipelines }
    }
}

/// Meshes under Cook-Torrance lighting.
#[derive(Clone)]
pub(super) struct MeshPipelines {
    /// What a whole scene shares.
    pub(super) scene_group: GroupLayout,
    pub(super) material_group: GroupLayout,
    /// `None` where the colour format cannot be multisampled and resolved 4x.
    pub(super) four_samples: Option<MeshSampledPipelines>,
    pub(super) one_sample: MeshSampledPipelines,
}

/// The mesh pipelines of one sample count.
#[derive(Clone)]
pub(super) struct MeshSampledPipelines {
    pub(super) opaque: SidedPipelines,
    /// Both faces, into the WBOIT targets. `None` at 4x where one of their formats cannot be
    /// multisampled and resolved: a scene with translucent instances then draws at 1x.
    pub(super) translucent: Option<wgpu::RenderPipeline>,
}

impl MeshPipelines {
    fn new(gpu: PipelineDevice<'_>, color_format: wgpu::TextureFormat) -> Self {
        let shader = gpu.shader("FLUI Scene3d PBR Shader", crate::shaders::SCENE3D_PBR);
        let scene_group = gpu.bind_group_layout(
            "FLUI Scene3d Scene BGL",
            &[
                uniform_at_offset(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture(1, wgpu::TextureSampleType::Depth),
                sampler(2, wgpu::SamplerBindingType::Comparison),
                // The split-sum DFG table and its clamping sampler (ADR-0435 §3).
                texture(3, FILTERABLE),
                sampler(4, wgpu::SamplerBindingType::Filtering),
                // The environment map (ADR-0569), read through the same sampler.
                cube_texture(5),
            ],
        );
        let [range_map, range_params] = ImageRangeBinding::layout_entries();
        let material_group = gpu.bind_group_layout(
            "FLUI Scene3d Material BGL",
            &[
                sampler(0, wgpu::SamplerBindingType::Filtering),
                texture(1, FILTERABLE),
                texture(2, FILTERABLE),
                range_map,
                range_params,
                texture(5, FILTERABLE),
                texture(6, FILTERABLE),
                texture(7, FILTERABLE),
            ],
        );
        let layout = gpu.pipeline_layout(
            "FLUI Scene3d PBR PL",
            &[&scene_group, &material_group].map(Some),
        );

        let build = |samples: u32, cull: Option<wgpu::Face>, phase: Phase| {
            let (label, entry_point) = match phase {
                Phase::Opaque => ("FLUI Scene3d PBR Pipeline", "fs_main"),
                Phase::Translucent => ("FLUI Scene3d PBR WBOIT Pipeline", "fs_wboit"),
            };
            gpu.render_pipeline(
                &layout,
                &PipelineDescriptor {
                    label,
                    vertex: Stage::new(&shader, "vs_main"),
                    buffers: &[
                        Some(vertices(&wgpu::vertex_attr_array![
                            0 => Float32x3,
                            1 => Float32x3,
                            2 => Float32x4,
                            3 => Float32x2,
                        ])),
                        Some(instances(&PBR_INSTANCE_ATTRIBUTES)),
                    ],
                    fragment: Some((
                        Stage::new(&shader, entry_point),
                        &phase.targets(color_format),
                    )),
                    primitive: triangles(cull),
                    depth_stencil: Some(phase.depth()),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                },
            )
        };
        let sampled = |samples: u32, translucent: bool| MeshSampledPipelines {
            opaque: SidedPipelines::new(|cull| build(samples, cull, Phase::Opaque)),
            translucent: translucent.then(|| build(samples, None, Phase::Translucent)),
        };
        let resolves_four = |format: wgpu::TextureFormat| {
            let features = format.guaranteed_format_features(gpu.device().features());
            features.flags.contains(
                wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4
                    | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE,
            )
        };
        let four_samples = resolves_four(color_format).then(|| {
            sampled(
                4,
                resolves_four(WBOIT_ACCUM_FORMAT) && resolves_four(WBOIT_WEIGHT_FORMAT),
            )
        });
        let one_sample = sampled(1, true);
        Self {
            scene_group,
            material_group,
            four_samples,
            one_sample,
        }
    }
}

/// 2D cards seen through a camera, one sample.
#[derive(Clone)]
pub(super) struct CardPipelines {
    pub(super) group: GroupLayout,
    pub(super) opaque: SidedPipelines,
    pub(super) translucent: SidedPipelines,
}

impl CardPipelines {
    fn new(gpu: PipelineDevice<'_>, color_format: wgpu::TextureFormat) -> Self {
        let shader = gpu.shader(
            "FLUI Scene3d Projective Card Shader",
            crate::shaders::SCENE3D_PROJECTIVE_CARD,
        );
        let [range_map, range_params] = ImageRangeBinding::layout_entries();
        let group = gpu.bind_group_layout(
            "FLUI Scene3d Card BGL",
            &[
                sampler(0, wgpu::SamplerBindingType::Filtering),
                texture(1, FILTERABLE),
                range_map,
                range_params,
            ],
        );
        let layout = gpu.pipeline_layout("FLUI Scene3d Card PL", &[Some(&group)]);
        let build = |cull: Option<wgpu::Face>, phase: Phase| {
            let (label, entry_point) = match phase {
                Phase::Opaque => ("FLUI Projective Card Opaque Pipeline", "fs_opaque"),
                Phase::Translucent => ("FLUI Projective Card WBOIT Pipeline", "fs_wboit"),
            };
            gpu.render_pipeline(
                &layout,
                &PipelineDescriptor {
                    label,
                    vertex: Stage::new(&shader, "vs_main"),
                    buffers: &[Some(card_instances(&CARD_INSTANCE_ATTRIBUTES))],
                    fragment: Some((
                        Stage::new(&shader, entry_point),
                        &phase.targets(color_format),
                    )),
                    primitive: triangles(cull),
                    depth_stencil: Some(phase.depth()),
                    multisample: wgpu::MultisampleState::default(),
                },
            )
        };
        let opaque = SidedPipelines::new(|cull| build(cull, Phase::Opaque));
        let translucent = SidedPipelines::new(|cull| build(cull, Phase::Translucent));
        Self {
            group,
            opaque,
            translucent,
        }
    }
}

/// The accumulated translucent colour over the opaque image: one triangle over the whole target.
#[derive(Clone)]
pub(super) struct CompositePipeline {
    pub(super) group: GroupLayout,
    pub(super) pipeline: wgpu::RenderPipeline,
}

impl CompositePipeline {
    fn new(gpu: PipelineDevice<'_>, color_format: wgpu::TextureFormat) -> Self {
        let shader = gpu.shader(
            "FLUI Scene3d WBOIT Resolve Shader",
            crate::shaders::SCENE3D_WBOIT_RESOLVE,
        );
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let group = gpu.bind_group_layout(
            "FLUI WBOIT Resolve BGL",
            &[texture(0, unfiltered), texture(1, unfiltered)],
        );
        let layout = gpu.pipeline_layout("FLUI WBOIT Resolve PL", &[Some(&group)]);
        let pipeline = gpu.render_pipeline(
            &layout,
            &PipelineDescriptor {
                label: "FLUI WBOIT Resolve Pipeline",
                vertex: Stage::new(&shader, "vs_main"),
                buffers: &[],
                fragment: Some((
                    Stage::new(&shader, "fs_main"),
                    &[Some(premultiplied(color_format))],
                )),
                primitive: triangles(None),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
            },
        );
        Self { group, pipeline }
    }
}

/// Which of a scene's two passes over its image a pipeline draws in.
#[derive(Clone, Copy)]
enum Phase {
    /// Into the colour target, in depth order: the depth is tested and written.
    Opaque,
    /// Into the WBOIT targets, in any order: the opaque depth is tested, and nothing is written.
    Translucent,
}

impl Phase {
    /// The targets a pipeline of the phase writes, over an image of `color_format`.
    fn targets(
        self,
        color_format: wgpu::TextureFormat,
    ) -> SmallVec<[Option<wgpu::ColorTargetState>; 2]> {
        match self {
            Self::Opaque => smallvec![Some(premultiplied(color_format))],
            Self::Translucent => smallvec![
                Some(target(WBOIT_ACCUM_FORMAT, WBOIT_BLEND)),
                Some(target(WBOIT_WEIGHT_FORMAT, WBOIT_BLEND)),
            ],
        }
    }

    fn depth(self) -> wgpu::DepthStencilState {
        depth(matches!(self, Self::Opaque))
    }
}

/// The scene's depth, tested for the nearest and written if `writes`.
fn depth(writes: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(writes),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

/// A target that premultiplied colour is drawn over.
fn premultiplied(format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
    target(format, wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)
}

fn target(format: wgpu::TextureFormat, blend: wgpu::BlendState) -> wgpu::ColorTargetState {
    wgpu::ColorTargetState {
        format,
        blend: Some(blend),
        write_mask: wgpu::ColorWrites::ALL,
    }
}

/// The blending of both WBOIT targets: colour adds, alpha multiplies by what the source leaves
/// uncovered. GLES 3.0 and WebGL2 have one blend state for all of a pass's targets
/// (`DownlevelFlags::INDEPENDENT_BLEND`).
const WBOIT_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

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

/// The buffer of a mesh's vertices, of which a shader reads `attributes`.
fn vertices(attributes: &[wgpu::VertexAttribute]) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: size_of::<GpuVertex3d>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes,
    }
}

/// The transform, the parameters, the part of its texture and the headroom of a card.
const CARD_INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    0 => Float32x4,
    1 => Float32x4,
    2 => Float32x4,
    3 => Float32x4,
    4 => Float32x4,
    5 => Float32x4,
    6 => Float32,
];

/// The buffer of a pass's cards, of which a shader reads `attributes`.
fn card_instances(attributes: &[wgpu::VertexAttribute]) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: CARD_INSTANCE_SIZE,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes,
    }
}

/// The buffer of a batch's instances, of which a shader reads `attributes`.
fn instances(attributes: &[wgpu::VertexAttribute]) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: MESH_INSTANCE_SIZE,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes,
    }
}

/// Triangles whose front is counterclockwise, without the faces of `cull`.
fn triangles(cull: Option<wgpu::Face>) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        cull_mode: cull,
        front_face: wgpu::FrontFace::Ccw,
        ..Default::default()
    }
}

/// What a filtering sampler reads.
const FILTERABLE: wgpu::TextureSampleType = wgpu::TextureSampleType::Float { filterable: true };

fn texture(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type,
        },
        count: None,
    }
}

fn cube_texture(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::Cube,
            sample_type: FILTERABLE,
        },
        ..texture(binding, FILTERABLE)
    }
}

fn sampler(binding: u32, kind: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(kind),
        count: None,
    }
}

fn uniform(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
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

/// A uniform at a dynamic offset: one bind group over the frame buffer
/// serves every scene of every frame, each pass binding it at its scene's
/// region (ADR-0434).
fn uniform_at_offset(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: None,
        },
        ..uniform(binding, visibility)
    }
}
