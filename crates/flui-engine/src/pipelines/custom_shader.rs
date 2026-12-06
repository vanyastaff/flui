//! Pipelines for `Shader::Image(ImageShader)` (AOT pre-compiled) and
//! `Shader::Fragment(FragmentShader)` (`naga`-validated, AOT pre-compilable).

use std::num::NonZeroU64;

use bytemuck::{Pod, Zeroable};
use flui_painting::paint::{BlendMode, FragmentProgram};
use rustc_hash::FxHashMap;

use super::{PipelineDevice, variants::blend_state_for};
use crate::error::{Error, Result};

/// GPU uniform block matching `ImageShaderUniforms` in `image_shader.wgsl` (144 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct ImageShaderUniforms {
    pub(crate) bounds: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    pub(crate) inv_row0: [f32; 4],
    pub(crate) inv_row1: [f32; 4],
    pub(crate) image_meta: [f32; 4],
    pub(crate) atlas_uv: [f32; 4],
    pub(crate) flags: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<ImageShaderUniforms>() == 144);

/// GPU uniform block matching `CustomFragmentHost` in `custom_fragment_host.wgsl` (4192 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct CustomFragmentHostUniforms {
    pub(crate) bounds: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    pub(crate) paint_meta: [f32; 4],
    pub(crate) flags: [u32; 4],
    pub(crate) user_vec4s: [[f32; 4]; 256],
}

const _: () = assert!(std::mem::size_of::<CustomFragmentHostUniforms>() == 4192);

/// Maximum compiled user `FragmentProgram` pipelines retained per `CustomShaderPipelines`.
const MAX_CUSTOM_PIPELINES: usize = 128;

const MESH_VERTEX_ATTRS: &[wgpu::VertexAttribute] = &[wgpu::VertexAttribute {
    format: wgpu::VertexFormat::Float32x2,
    offset: 0,
    shader_location: 0,
}];

/// Pipelines and layouts for `Shader::Image` and `Shader::Fragment`.
pub(crate) struct CustomShaderPipelines {
    surface_format: wgpu::TextureFormat,
    pub(crate) image_shader_layout: wgpu::BindGroupLayout,
    image_shader_pipe_layout: wgpu::PipelineLayout,
    image_shader_module: wgpu::ShaderModule,
    image_shader_pipelines: FxHashMap<(BlendMode, bool), wgpu::RenderPipeline>,
    pub(crate) linear_sampler: wgpu::Sampler,
    pub(crate) nearest_sampler: wgpu::Sampler,

    pub(crate) custom_host_layout: wgpu::BindGroupLayout,
    custom_host_pipe_layout: wgpu::PipelineLayout,
    custom_fragment_pipelines: FxHashMap<(u64, BlendMode, bool), wgpu::RenderPipeline>,
}

impl CustomShaderPipelines {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport_layout: &wgpu::BindGroupLayout,
        clip_table_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = gpu.device();

        let image_shader_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("FLUI ImageShader Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(144),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
                ],
            });

        let image_shader_pipe_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("FLUI ImageShader Pipeline Layout"),
                bind_group_layouts: &[
                    Some(viewport_layout),
                    Some(&image_shader_layout),
                    Some(clip_table_layout),
                ],
                immediate_size: 0,
            });

        let image_shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI ImageShader Module"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::IMAGE_SHADER,
            )),
        });

        let mut image_shader_pipelines = FxHashMap::default();
        for mode in [BlendMode::SrcOver, BlendMode::Src, BlendMode::Plus] {
            let pipe = Self::build_pipeline(
                gpu,
                "FLUI ImageShader Pipeline",
                &image_shader_pipe_layout,
                &image_shader_module,
                surface_format,
                mode,
                false,
            );
            image_shader_pipelines.insert((mode, false), pipe);
        }

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI ImageShader Linear Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI ImageShader Nearest Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let custom_host_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("FLUI CustomFragment Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(4192),
                    },
                    count: None,
                }],
            });

        let custom_host_pipe_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("FLUI CustomFragment Pipeline Layout"),
                bind_group_layouts: &[
                    Some(viewport_layout),
                    Some(&custom_host_layout),
                    Some(clip_table_layout),
                ],
                immediate_size: 0,
            });

        Self {
            surface_format,
            image_shader_layout,
            image_shader_pipe_layout,
            image_shader_module,
            image_shader_pipelines,
            linear_sampler,
            nearest_sampler,
            custom_host_layout,
            custom_host_pipe_layout,
            custom_fragment_pipelines: FxHashMap::default(),
        }
    }

    fn build_pipeline(
        gpu: PipelineDevice<'_>,
        label: &str,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
        mode: BlendMode,
        is_mesh: bool,
    ) -> wgpu::RenderPipeline {
        let mesh_buffer_layout = [Some(wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: MESH_VERTEX_ATTRS,
        })];
        gpu.device()
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(if is_mesh { "vs_mesh" } else { "vs_main" }),
                    buffers: if is_mesh { &mesh_buffer_layout } else { &[] },
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend_state_for(mode)),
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
    }

    pub(crate) fn get_or_build_image_shader(
        &mut self,
        gpu: PipelineDevice<'_>,
        mode: BlendMode,
        is_mesh: bool,
    ) -> &wgpu::RenderPipeline {
        let format = self.surface_format;
        let layout = &self.image_shader_pipe_layout;
        let module = &self.image_shader_module;
        self.image_shader_pipelines
            .entry((mode, is_mesh))
            .or_insert_with(|| {
                Self::build_pipeline(
                    gpu,
                    "FLUI ImageShader Pipeline",
                    layout,
                    module,
                    format,
                    mode,
                    is_mesh,
                )
            })
    }

    /// Validate `program` with `naga` and pre-compile its `RenderPipeline` for `(mode, is_mesh)`.
    pub(crate) fn ensure_custom_fragment(
        &mut self,
        gpu: PipelineDevice<'_>,
        program: &FragmentProgram,
        mode: BlendMode,
        is_mesh: bool,
    ) -> Result<&wgpu::RenderPipeline> {
        let key = (program.id().get(), mode, is_mesh);
        if !self.custom_fragment_pipelines.contains_key(&key) {
            if self.custom_fragment_pipelines.len() >= MAX_CUSTOM_PIPELINES {
                self.custom_fragment_pipelines.clear();
            }
            let full_wgsl = format!(
                "{}\n{}\n{}",
                crate::shaders::CUSTOM_FRAGMENT_PREFIX,
                program.wgsl_source(),
                crate::shaders::CUSTOM_FRAGMENT_SUFFIX,
            );
            {
                use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};
                let parsed = wgpu::naga::front::wgsl::parse_str(&full_wgsl).map_err(|err| {
                    Error::InvalidFragmentShader {
                        label: program.label().to_owned(),
                        reason: err.emit_to_string(&full_wgsl),
                    }
                })?;
                let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
                validator
                    .validate(&parsed)
                    .map_err(|err| Error::InvalidFragmentShader {
                        label: program.label().to_owned(),
                        reason: err.to_string(),
                    })?;
            }
            let shader = gpu
                .device()
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(program.label()),
                    source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Owned(full_wgsl)),
                });
            let pipeline = Self::build_pipeline(
                gpu,
                program.label(),
                &self.custom_host_pipe_layout,
                &shader,
                self.surface_format,
                mode,
                is_mesh,
            );
            self.custom_fragment_pipelines.insert(key, pipeline);
        }
        Ok(self
            .custom_fragment_pipelines
            .get(&key)
            .expect("BUG: custom fragment pipeline just inserted"))
    }

    pub(crate) fn reclaim(&mut self) {
        self.custom_fragment_pipelines.clear();
    }
}
