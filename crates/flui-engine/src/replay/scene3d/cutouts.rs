//! The pipelines of cut-outs: surfaces that are there where their alpha reaches a cutoff
//! (`AlphaMode::Cutout`, ADR-0583).
//!
//! At four samples a cut-out is drawn twice in the opaque pass. First its depth alone, at the samples
//! of an edge its shader names (ADR-0619); then its light, where its depth is the one that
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
        SidedPipelines, attribute, depth, instances, mesh_pipeline, premultiplied, shadow_depth,
        triangles, vertices,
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
                        alpha_to_coverage: entry_point == BY_ALPHA,
                        cull,
                    },
                )
            })
        };
        let by_samples = if names_samples(&gpu.device().adapter_info()) {
            "fs_cutout_depth"
        } else {
            BY_ALPHA
        };
        let four_samples = || CutoutSampledPipelines {
            depth: Some(build(
                "FLUI Scene3d Cutout Depth Pipeline",
                by_samples,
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

/// Whether the shaders of `adapter` name the samples a cut-out covers (ADR-0619 §2).
pub(crate) fn names_samples(adapter: &wgpu::AdapterInfo) -> bool {
    takes_a_sample_mask(adapter.backend, adapter.vendor, cfg!(windows))
}

/// Intel, as a PCI vendor.
const INTEL: u32 = 0x8086;

fn takes_a_sample_mask(backend: wgpu::Backend, vendor: u32, is_windows: bool) -> bool {
    match backend {
        // WebGL2 has no `gl_SampleMask`, and OpenGL has one path wherever it runs.
        wgpu::Backend::Gl => false,
        // Vulkan has the mask as an array, and naga 31 writes one number
        // (VUID-SampleMask-SampleMask-04359). Intel's driver for Windows ends the program over it.
        wgpu::Backend::Vulkan => !(is_windows && vendor == INTEL),
        _ => true,
    }
}

/// The entry point whose alpha is the share of a pixel's samples a cut-out covers, for a device whose shaders name none.
const BY_ALPHA: &str = "fs_cutout_depth_by_alpha";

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
/// The place of a vertex, where it lies in the texture, and its colour, whose alpha is read.
const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 3] = [
    attribute(
        wgpu::VertexFormat::Float32x3,
        offset_of!(GpuVertex3d, position),
        0,
    ),
    attribute(
        wgpu::VertexFormat::Float32x2,
        offset_of!(GpuVertex3d, uvs),
        3,
    ),
    attribute(
        wgpu::VertexFormat::Unorm16x4,
        offset_of!(GpuVertex3d, color),
        14,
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

#[cfg(test)]
mod tests {
    use super::{INTEL, takes_a_sample_mask};
    use wgpu::Backend;

    /// The driver of an Intel for Windows is handed no sample mask through Vulkan: it ends the program as it builds
    /// the pipeline. Every other device but OpenGL's is.
    ///
    /// Red-check: ask for the mask on every device of Vulkan.
    /// ```diff
    /// src/replay/scene3d/cutouts.rs
    /// -wgpu::Backend::Vulkan => !(is_windows && vendor == INTEL),
    /// +wgpu::Backend::Vulkan => true,
    /// ```
    #[test]
    fn intels_vulkan_driver_for_windows_is_handed_no_sample_mask() {
        const NVIDIA: u32 = 0x10de;
        for (backend, vendor, is_windows, named) in [
            (Backend::Vulkan, INTEL, true, false),
            (Backend::Vulkan, INTEL, false, true),
            (Backend::Vulkan, NVIDIA, true, true),
            (Backend::Dx12, INTEL, true, true),
            (Backend::Metal, INTEL, false, true),
            (Backend::Gl, NVIDIA, true, false),
        ] {
            let answer = takes_a_sample_mask(backend, vendor, is_windows);
            assert_eq!(answer, named, "{backend:?} {vendor:#x} {is_windows}");
        }
    }
}
