//! The pipelines of cut-outs: surfaces that are there where their alpha reaches a cutoff
//! (`AlphaMode::Cutout`, ADR-0580).
//!
//! At four samples a cut-out is drawn twice in the opaque pass. First its depth alone, where the
//! alpha says which samples of an edge it covers; then its light, where its depth is the one that
//! stands. So the colour is stored whole at every sample it covers, and the surfaces of one mesh
//! hide each other right in any order. At one sample a pixel is covered or not, and one draw does.

use std::mem::offset_of;

use crate::device::{
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::PipelineDevice,
};

use super::{
    pipelines::{
        MeshPipelineState, MeshPipelines, SHADOW_INSTANCE_ATTRIBUTES, ShadowPipeline,
        SidedPipelines, depth, instances, mesh_pipeline, premultiplied, shadow_depth, triangles,
        vertices,
    },
    uniforms::{GpuVertex3d, MeshInstance},
};

/// The pipelines that draw the cut-outs of a scene.
#[derive(Clone)]
pub(super) struct CutoutPipelines {
    /// The shape of a cut-out into a shadow atlas.
    pub(super) shadow: SidedPipelines,
    /// `None` where the colour format cannot be multisampled and resolved 4x.
    pub(super) four_samples: Option<CutoutSampledPipelines>,
    pub(super) one_sample: CutoutSampledPipelines,
}

/// The pipelines of the opaque pass at one sample count.
#[derive(Clone)]
pub(super) struct CutoutSampledPipelines {
    /// Drawn before `light`, where a pixel may be covered in part.
    pub(super) depth: Option<SidedPipelines>,
    pub(super) light: SidedPipelines,
}

impl CutoutPipelines {
    /// Those that draw beside `meshes` and `shadow` over an image of `color_format`.
    pub(super) fn new(
        gpu: PipelineDevice<'_>,
        color_format: wgpu::TextureFormat,
        meshes: &MeshPipelines,
        shadow: &ShadowPipeline,
    ) -> Self {
        let build = |label, entry_point, target, depth: wgpu::DepthStencilState, samples| {
            let targets = [Some(target)];
            SidedPipelines::new(|cull| {
                mesh_pipeline(
                    gpu,
                    [&meshes.scene_group, &meshes.material_group],
                    &MeshPipelineState {
                        label,
                        entry_point,
                        targets: &targets,
                        depth: depth.clone(),
                        samples,
                        alpha_to_coverage: entry_point == COVERAGE,
                        cull,
                    },
                )
            })
        };
        let four_samples = || CutoutSampledPipelines {
            depth: Some(build(
                "FLUI Scene3d Cutout Depth Pipeline",
                COVERAGE,
                wgpu::ColorTargetState {
                    format: color_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                },
                depth(true),
                4,
            )),
            light: build(
                "FLUI Scene3d Cutout Light Pipeline",
                "fs_cutout_light",
                premultiplied(color_format),
                wgpu::DepthStencilState {
                    depth_compare: Some(wgpu::CompareFunction::Equal),
                    ..depth(false)
                },
                4,
            ),
        };
        Self {
            shadow: shadow_pipelines(gpu, meshes, shadow),
            four_samples: meshes.four_samples.is_some().then(four_samples),
            one_sample: CutoutSampledPipelines {
                depth: None,
                light: build(
                    "FLUI Scene3d Cutout Pipeline",
                    "fs_cutout",
                    premultiplied(color_format),
                    depth(true),
                    1,
                ),
            },
        }
    }
}

/// The entry point whose alpha is the share of a pixel's samples a cut-out covers.
const COVERAGE: &str = "fs_cutout_coverage";

/// The shadow pipelines whose fragment stage reads the alpha of a material.
fn shadow_pipelines(
    gpu: PipelineDevice<'_>,
    meshes: &MeshPipelines,
    shadow: &ShadowPipeline,
) -> SidedPipelines {
    let shader = gpu.shader(
        "FLUI Scene3d Cutout Shadow Shader",
        crate::shaders::SCENE3D_SHADOW_CUTOUT,
    );
    let layout = gpu.pipeline_layout(
        "FLUI Scene3d Cutout Shadow PL",
        &[Some(&shadow.group), Some(&meshes.material_group)],
    );
    let mut attributes = SHADOW_INSTANCE_ATTRIBUTES.to_vec();
    attributes.extend(ALPHA_ATTRIBUTES);
    SidedPipelines::new(|cull| {
        gpu.render_pipeline(
            &layout,
            &PipelineDescriptor {
                label: "FLUI Scene3d Cutout Shadow Pipeline",
                vertex: Stage::new(&shader, "vs_main"),
                buffers: &[
                    Some(vertices(&VERTEX_ATTRIBUTES)),
                    Some(instances(&attributes)),
                ],
                fragment: Some((Stage::new(&shader, "fs_main"), &[])),
                primitive: triangles(cull),
                depth_stencil: Some(shadow_depth()),
                multisample: wgpu::MultisampleState::default(),
            },
        )
    })
}
/// The place of a vertex and where it lies in the texture.
const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 2] = [
    attribute(
        wgpu::VertexFormat::Float32x3,
        offset_of!(GpuVertex3d, position),
        0,
    ),
    attribute(
        wgpu::VertexFormat::Float32x2,
        offset_of!(GpuVertex3d, uv),
        3,
    ),
];

/// What the shadow of a cut-out reads of an instance beside its matrix: the cutoff and the alpha of
/// its base colour, each the last of four.
const ALPHA_ATTRIBUTES: [wgpu::VertexAttribute; 2] = [
    attribute(
        wgpu::VertexFormat::Float32,
        offset_of!(MeshInstance, normal_col2) + 12,
        10,
    ),
    attribute(
        wgpu::VertexFormat::Float32,
        offset_of!(MeshInstance, base_color) + 12,
        11,
    ),
];

const fn attribute(
    format: wgpu::VertexFormat,
    offset: usize,
    shader_location: u32,
) -> wgpu::VertexAttribute {
    wgpu::VertexAttribute {
        format,
        offset: offset as wgpu::BufferAddress,
        shader_location,
    }
}
