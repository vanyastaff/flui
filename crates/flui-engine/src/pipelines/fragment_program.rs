//! Pipelines for `Shader::Image(ImageShader)` and `Shader::Fragment(FragmentShader)`.

use std::num::NonZeroU64;

use bytemuck::{Pod, Zeroable};
use flui_painting::paint::{BlendMode, FragmentProgram};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    PipelineDevice,
    variants::{PassDepth, StrokeDepth, blend_state_for},
};
#[cfg(not(target_arch = "wasm32"))]
use crate::error::Error;
use crate::error::Result;

/// GPU uniform block matching `ImageShaderUniforms` in `image_shader.wgsl` (160 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct ImageShaderUniforms {
    pub(crate) bounds: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) corner_radii_y: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    pub(crate) inv_row0: [f32; 4],
    pub(crate) inv_row1: [f32; 4],
    pub(crate) image_meta: [f32; 4],
    pub(crate) atlas_uv: [f32; 4],
    pub(crate) flags: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<ImageShaderUniforms>() == 160);

const _: () = assert!(std::mem::size_of::<FragmentProgramSlot>() == 64);
const _: () = assert!(std::mem::size_of::<FragmentProgramHostUniforms>() == 4464);

/// What `ImageShaderUniforms::flags[3]` tells `image_shader.wgsl`, packed by
/// [`Self::bits`] into the `FLAG_*` bits and the `VERTEX_BLEND_SHIFT` field the
/// shader declares (`image_shader_flags_are_the_shaders`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImageShaderFlags {
    /// The mip chain is read (`FLAG_MIP_LOD`).
    pub(crate) mip_lod: bool,
    /// The image has a texture of its own, not an atlas rectangle
    /// (`FLAG_STANDALONE`).
    pub(crate) standalone: bool,
    /// A mesh's triangles are the coverage (`FLAG_MESH`).
    pub(crate) mesh: bool,
    /// `FilterQuality::High`: the cubic where the draw magnifies
    /// (`FLAG_BICUBIC`).
    pub(crate) bicubic: bool,
    /// The `blend_mode_number` vertex colours combine with the sample by
    /// (`FLAG_VERTEX_COLORS`, the number in bits 8 to 15).
    pub(crate) vertex_blend: Option<u32>,
}

impl ImageShaderFlags {
    const MIP_LOD: u32 = 1;
    const STANDALONE: u32 = 2;
    const MESH: u32 = 4;
    const VERTEX_COLORS: u32 = 8;
    const BICUBIC: u32 = 16;
    const VERTEX_BLEND_SHIFT: u32 = 8;

    /// The packed bits.
    pub(crate) fn bits(self) -> u32 {
        let flag = |set: bool, bit: u32| if set { bit } else { 0 };
        flag(self.mip_lod, Self::MIP_LOD)
            | flag(self.standalone, Self::STANDALONE)
            | flag(self.mesh, Self::MESH)
            | flag(self.bicubic, Self::BICUBIC)
            | self.vertex_blend.map_or(0, |number| {
                Self::VERTEX_COLORS | (number << Self::VERTEX_BLEND_SHIFT)
            })
    }
}

/// Per-slot image metadata in [`FragmentProgramHostUniforms`] (64 bytes, ADR-0467 §1).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct FragmentProgramSlot {
    /// `[u0, v0, u1, v1]` in the backing texture.
    pub(crate) atlas_uv: [f32; 4],
    /// Inverse 2×3 affine transform row 0 (`[m00, m01, tx, 0]`) applied to slot `uv`.
    pub(crate) inv_row0: [f32; 4],
    /// Inverse 2×3 affine transform row 1 (`[m10, m11, ty, 0]`) applied to slot `uv`.
    pub(crate) inv_row1: [f32; 4],
    /// `[tile_x, tile_y, flags, 0]` (`flags`: bit 0 = bound, bit 1 = standalone, bit 2 = bicubic).
    pub(crate) meta: [u32; 4],
}

impl FragmentProgramSlot {
    pub(crate) const FLAG_BOUND: u32 = 1;
    pub(crate) const FLAG_STANDALONE: u32 = 2;
    pub(crate) const FLAG_BICUBIC: u32 = 4;
    pub(crate) const FLAG_NEAREST: u32 = 8;
}

/// GPU uniform block matching `FragmentProgramHost` in `fragment_program_host.wgsl` (4464 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct FragmentProgramHostUniforms {
    pub(crate) bounds: [f32; 4],
    pub(crate) corner_radii: [f32; 4],
    pub(crate) corner_radii_y: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    pub(crate) paint_meta: [f32; 4],
    pub(crate) flags: [u32; 4],
    pub(crate) slots: [FragmentProgramSlot; 4],
    pub(crate) user_vec4s: [[f32; 4]; 256],
}

/// Maximum compiled user `FragmentProgram` pipelines retained before LRU eviction.
const MAX_FRAGMENT_PIPELINES: usize = 128;

const MESH_VERTEX_ATTRS: &[wgpu::VertexAttribute] = &[wgpu::VertexAttribute {
    format: wgpu::VertexFormat::Float32x2,
    offset: 0,
    shader_location: 0,
}];

/// A [`crate::record::command_ir::TexturedMeshVertex`]: its unit position, the
/// point the image is sampled at and its colour.
const TEXTURED_MESH_VERTEX_ATTRS: &[wgpu::VertexAttribute] =
    &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];

/// What a shader fill's pipeline draws: the rounded box of the op's bounds, a
/// mesh of positions, or a textured mesh, whose vertex entry and buffer
/// layout differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShaderGeometryKind {
    /// Six vertices of the bounds, no buffer (`vs_main`).
    Quad,
    /// Positions in the bounds (`vs_mesh`).
    Mesh,
    /// Positions, sample points and colours (`vs_textured_mesh`); only the
    /// image shader has the entry.
    TexturedMesh,
}

/// What a fragment program's pipeline draws: a program has no textured-mesh
/// entry, so a textured mesh samples an image shader only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProgramGeometry {
    /// Six vertices of the bounds (`vs_main`), depth-free.
    Quad,
    /// Positions in the bounds (`vs_mesh`), depth-free (filled mesh).
    Mesh,
    /// Stroked positions in the bounds (`vs_mesh`), with single-coverage
    /// `Depth16Unorm` (`Greater`, write on, ADR-0481 §4).
    StrokedMesh,
}

impl ProgramGeometry {
    const fn kind(self) -> ShaderGeometryKind {
        match self {
            Self::Quad => ShaderGeometryKind::Quad,
            Self::Mesh | Self::StrokedMesh => ShaderGeometryKind::Mesh,
        }
    }

    const fn depth(self) -> PassDepth {
        match self {
            Self::Quad | Self::Mesh => PassDepth::None,
            Self::StrokedMesh => PassDepth::SingleCoverage,
        }
    }
}

impl ShaderGeometryKind {
    /// The geometry a fragment program draws this as: `None` for a textured
    /// mesh, which no program reads.
    pub(crate) const fn program(self, stroke_depth: StrokeDepth) -> Option<ProgramGeometry> {
        match (self, stroke_depth) {
            (Self::Quad, _) => Some(ProgramGeometry::Quad),
            (Self::Mesh, StrokeDepth::Absent) => Some(ProgramGeometry::Mesh),
            (Self::Mesh, StrokeDepth::Present) => Some(ProgramGeometry::StrokedMesh),
            (Self::TexturedMesh, _) => None,
        }
    }

    const fn entry_point(self) -> &'static str {
        match self {
            Self::Quad => "vs_main",
            Self::Mesh => "vs_mesh",
            Self::TexturedMesh => "vs_textured_mesh",
        }
    }

    const fn vertex_buffer(self) -> Option<wgpu::VertexBufferLayout<'static>> {
        match self {
            Self::Quad => None,
            Self::Mesh => Some(wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: MESH_VERTEX_ATTRS,
            }),
            Self::TexturedMesh => Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<crate::record::command_ir::TexturedMeshVertex>()
                    as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: TEXTURED_MESH_VERTEX_ATTRS,
            }),
        }
    }
}

#[derive(Clone)]
struct CachedFragmentPipeline {
    pipeline: wgpu::RenderPipeline,
    last_used: u64,
}

/// Pipelines and layouts for `Shader::Image` and `Shader::Fragment`.
#[derive(Clone)]
pub(crate) struct FragmentProgramPipelines {
    surface_format: wgpu::TextureFormat,
    pub(crate) image_shader_layout: wgpu::BindGroupLayout,
    image_shader_pipe_layout: wgpu::PipelineLayout,
    image_shader_module: wgpu::ShaderModule,
    image_shader_pipelines:
        FxHashMap<(BlendMode, ShaderGeometryKind, StrokeDepth), wgpu::RenderPipeline>,
    /// The sampler of a filtered image shader: [`super::samplers::TRILINEAR_IMAGE`],
    /// trilinear with anisotropy, as an image draw's.
    pub(crate) image_sampler: super::samplers::ReplaySampler,
    pub(crate) nearest_sampler: super::samplers::ReplaySampler,

    pub(crate) host_layout: wgpu::BindGroupLayout,
    host_pipe_layout: wgpu::PipelineLayout,
    /// Shared 1×1 transparent RGBA8 texture bound for unbound image slots and
    /// non-filter `flui_input_tex` (ADR-0467 §1).
    pub(crate) transparent_1x1_view: wgpu::TextureView,
    fragment_pipelines: FxHashMap<ProgramPipelineKey, CachedFragmentPipeline>,
    access_serial: u64,
    /// The pipelines the context's registered programs ask for
    /// (ADR-0456 §1, ADR-0467 §3): `registered` holds these and no other.
    wanted: FxHashSet<ProgramPipelineKey>,
    /// The pipelines of `wanted` built so far, by a registration, a warm-up
    /// or the frame that first drew one: neither the bound of
    /// `fragment_pipelines` nor a memory trim lets one go, only a
    /// registration that no longer asks for it.
    registered: FxHashMap<ProgramPipelineKey, wgpu::RenderPipeline>,
}

/// How a [`FragmentProgram`] is used in a draw (ADR-0467 §3).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProgramUse {
    /// Fill shader on a paint (`Shader::Fragment`).
    Paint,
    /// Image filter pass (`ImageFilter::Program`) sampling `flui_input`.
    Filter,
    /// Shader mask (`ShaderMask` with `Shader::Fragment`) over mask bounds.
    Mask,
}

/// A fragment program's pipeline: the program's id, the blend mode it is
/// drawn under, the geometry it fills, and its use (ADR-0467 §3).
pub(crate) type ProgramPipelineKey = (u64, BlendMode, ProgramGeometry, ProgramUse);

/// The blend mode an image shader's or a fragment program's own pipeline
/// draws a paint of `mode` under: a mode the frame composites through an
/// isolated layer ([`shader_fill_draws_isolated`]) draws the fill under
/// `SrcOver` into that layer.
pub(crate) fn shader_fill_draw_mode(mode: BlendMode) -> BlendMode {
    if shader_fill_draws_isolated(mode) {
        BlendMode::SrcOver
    } else {
        mode
    }
}

/// Whether a shader fill of `mode` is drawn into an isolated layer and
/// composited under `mode` from there: an advanced mode, or one whose
/// partial coverage does not fold into its alpha.
pub(crate) fn shader_fill_draws_isolated(mode: BlendMode) -> bool {
    mode.is_advanced() || crate::pipelines::variants::coverage_must_not_fold(mode)
}

impl FragmentProgramPipelines {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport_layout: &wgpu::BindGroupLayout,
        clip_table_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = gpu.device();

        let [image_map, image_range] =
            crate::resources::image_range::ImageRangeBinding::layout_entries();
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
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<ImageShaderUniforms>() as u64,
                            ),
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
                    image_map,
                    image_range,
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
                ShaderGeometryKind::Quad,
                PassDepth::None,
            );
            image_shader_pipelines
                .insert((mode, ShaderGeometryKind::Quad, StrokeDepth::Absent), pipe);
        }

        let image_sampler =
            super::samplers::ReplaySampler::new(device, &super::samplers::TRILINEAR_IMAGE);
        let nearest_sampler =
            super::samplers::ReplaySampler::new(device, &super::samplers::NEAREST);

        let tex_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let host_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI FragmentProgram Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(std::mem::size_of::<
                            FragmentProgramHostUniforms,
                        >() as u64),
                    },
                    count: None,
                },
                tex_entry(1),
                sampler_entry(2),
                tex_entry(3),
                sampler_entry(4),
                tex_entry(5),
                sampler_entry(6),
                tex_entry(7),
                sampler_entry(8),
                tex_entry(9),
                sampler_entry(10),
            ],
        });

        let host_pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI FragmentProgram Pipeline Layout"),
            bind_group_layouts: &[
                Some(viewport_layout),
                Some(&host_layout),
                Some(clip_table_layout),
            ],
            immediate_size: 0,
        });

        let transparent_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FLUI FragmentProgram Transparent 1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let transparent_1x1_view =
            transparent_tex.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            surface_format,
            image_shader_layout,
            image_shader_pipe_layout,
            image_shader_module,
            image_shader_pipelines,
            image_sampler,
            nearest_sampler,
            host_layout,
            host_pipe_layout,
            transparent_1x1_view,
            fragment_pipelines: FxHashMap::default(),
            access_serial: 0,
            wanted: FxHashSet::default(),
            registered: FxHashMap::default(),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal pipeline builder shared by ImageShader and FragmentProgram"
    )]
    fn build_pipeline(
        gpu: PipelineDevice<'_>,
        label: &str,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
        mode: BlendMode,
        geometry: ShaderGeometryKind,
        depth: PassDepth,
    ) -> wgpu::RenderPipeline {
        let buffers = [geometry.vertex_buffer()];
        gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(geometry.entry_point()),
                buffers: if buffers[0].is_some() { &buffers } else { &[] },
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(blend_state_for(mode).expect(
                        "BUG: a shader fill with an advanced mode draws SrcOver into an isolated target",
                    )),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: depth.state(),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    pub(crate) fn get_or_build_image_shader(
        &mut self,
        gpu: PipelineDevice<'_>,
        mode: BlendMode,
        geometry: ShaderGeometryKind,
        stroke_depth: StrokeDepth,
    ) -> &wgpu::RenderPipeline {
        let format = self.surface_format;
        let layout = &self.image_shader_pipe_layout;
        let module = &self.image_shader_module;
        self.image_shader_pipelines
            .entry((mode, geometry, stroke_depth))
            .or_insert_with(|| {
                Self::build_pipeline(
                    gpu,
                    "FLUI ImageShader Pipeline",
                    layout,
                    module,
                    format,
                    mode,
                    geometry,
                    PassDepth::single_coverage(stroke_depth),
                )
            })
    }

    /// Validate `program` with `naga` and ensure its `RenderPipeline` for
    /// `(mode, geometry, program_use)`.
    pub(crate) fn ensure_fragment_program(
        &mut self,
        gpu: PipelineDevice<'_>,
        program: &FragmentProgram,
        mode: BlendMode,
        geometry: ProgramGeometry,
        program_use: ProgramUse,
    ) -> Result<&wgpu::RenderPipeline> {
        let key = (program.id().get(), mode, geometry, program_use);
        if self.wanted.contains(&key) {
            // A registered program's pipeline stays with the registration
            // whoever builds it first, this frame included.
            if !self.registered.contains_key(&key) {
                let pipeline = match self.fragment_pipelines.remove(&key) {
                    Some(cached) => cached.pipeline,
                    None => self.compile(gpu, program, mode, geometry, program_use)?,
                };
                self.registered.insert(key, pipeline);
            }
            return Ok(&self.registered[&key]);
        }
        self.access_serial = self.access_serial.saturating_add(1);
        let serial = self.access_serial;

        if !self.fragment_pipelines.contains_key(&key) {
            if self.fragment_pipelines.len() >= MAX_FRAGMENT_PIPELINES
                && let Some((&lru_key, _)) = self
                    .fragment_pipelines
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
            {
                self.fragment_pipelines.remove(&lru_key);
            }
            let pipeline = self.compile(gpu, program, mode, geometry, program_use)?;
            self.fragment_pipelines.insert(
                key,
                CachedFragmentPipeline {
                    pipeline,
                    last_used: serial,
                },
            );
        }

        let entry = self
            .fragment_pipelines
            .get_mut(&key)
            .expect("BUG: fragment program pipeline just inserted");
        entry.last_used = serial;
        Ok(&entry.pipeline)
    }

    /// Validates `program` and compiles its pipeline for `mode`, `geometry`,
    /// and `program_use`.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unnecessary_wraps,
            reason = "wasm32 delegates WGSL validation to WebGPU and shares the fallible signature \
                      with native"
        )
    )]
    fn compile(
        &self,
        gpu: PipelineDevice<'_>,
        program: &FragmentProgram,
        mode: BlendMode,
        geometry: ProgramGeometry,
        program_use: ProgramUse,
    ) -> Result<wgpu::RenderPipeline> {
        let full_wgsl = host_module_source(program);
        #[cfg(not(target_arch = "wasm32"))]
        validate_host_module(&full_wgsl, program.label())?;
        let shader = gpu
            .device()
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(program.label()),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Owned(full_wgsl)),
            });
        match program_use {
            ProgramUse::Filter => Ok(gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(program.label()),
                layout: Some(&self.host_pipe_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_filter"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_filter"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.surface_format,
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
                cache: None,
            })),
            ProgramUse::Paint | ProgramUse::Mask => Ok(Self::build_pipeline(
                gpu,
                program.label(),
                &self.host_pipe_layout,
                &shader,
                self.surface_format,
                mode,
                geometry.kind(),
                geometry.depth(),
            )),
        }
    }

    /// Builds the pipelines `draws` asks for that this cache does not keep
    /// for its registration, moving one the bounded cache holds instead of
    /// building it again, and answers whether any pipeline was newly added to
    /// the registered map.
    ///
    /// # Errors
    /// `Error::InvalidFragmentShader` when `naga` rejects the program.
    pub(crate) fn build_registered(
        &mut self,
        gpu: PipelineDevice<'_>,
        draws: &crate::pipelines::registered::ProgramDraws,
    ) -> Result<bool> {
        let id = draws.program().id().get();
        let mut added = false;
        for (mode, geometry, program_use) in draws.pipelines() {
            let was_registered = self
                .registered
                .contains_key(&(id, mode, geometry, program_use));
            let _pipeline =
                self.ensure_fragment_program(gpu, draws.program(), mode, geometry, program_use)?;
            added |= !was_registered;
        }
        Ok(added)
    }

    /// Takes `wanted` as the pipelines the registered programs ask for,
    /// letting go of every registered pipeline outside it: an
    /// unregistered program's, and the modes and geometries a program
    /// registered again no longer names.
    pub(crate) fn keep_registered(&mut self, wanted: FxHashSet<ProgramPipelineKey>) {
        self.registered.retain(|key, _| wanted.contains(key));
        self.wanted = wanted;
    }

    /// Whether `key` is built and held under the registration.
    pub(crate) fn holds_registered(&self, key: &ProgramPipelineKey) -> bool {
        self.registered.contains_key(key)
    }

    /// Lets go of the pipelines of the programs nobody registered, the
    /// bounded cache a frame fills; the registered ones stay.
    pub(crate) fn reclaim(&mut self) {
        self.fragment_pipelines.clear();
    }

    /// Takes the image-shader pipelines `other` built that this cache has
    /// not, `other` being a clone of this cache a warm-up built further
    /// (ADR-0456 §6).
    ///
    /// The pipelines of the programs nobody registered are not taken: this
    /// cache evicts and reclaims them, and a clone made before that still
    /// holds the ones it let go. Of the registered programs' pipelines it
    /// takes those this cache's registration asks for, so one a program
    /// left behind when `other` was cloned stays out.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        // Every field is named, so a cache added here is absorbed or does
        // not compile.
        let Self {
            image_shader_pipelines,
            registered,
            // An application's programs: this cache's own to evict.
            fragment_pipelines: _,
            access_serial: _,
            // This cache's registration is the current one.
            wanted: _,
            // What `new` built, the same objects in both.
            surface_format: _,
            image_shader_layout: _,
            image_shader_pipe_layout: _,
            image_shader_module: _,
            image_sampler: _,
            nearest_sampler: _,
            host_layout: _,
            host_pipe_layout: _,
            transparent_1x1_view: _,
        } = other;
        for (key, pipeline) in image_shader_pipelines {
            self.image_shader_pipelines.entry(key).or_insert(pipeline);
        }
        for (key, pipeline) in registered {
            if self.wanted.contains(&key) {
                self.registered.entry(key).or_insert(pipeline);
            }
        }
    }

    /// How many pipelines of an application's programs this cache holds.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn program_pipelines(&self) -> usize {
        self.fragment_pipelines.len() + self.registered.len()
    }

    /// The registered pipelines this cache keeps, by key.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn registered_pipelines(
        &self,
    ) -> &FxHashMap<ProgramPipelineKey, wgpu::RenderPipeline> {
        &self.registered
    }
}

/// `program`'s WGSL between the host's prefix and suffix: the module its
/// pipelines compile.
fn host_module_source(program: &FragmentProgram) -> String {
    format!(
        "{}\n{}\n{}",
        crate::shaders::FRAGMENT_PROGRAM_PREFIX,
        program.wgsl_source(),
        crate::shaders::FRAGMENT_PROGRAM_SUFFIX,
    )
}

/// Checks `program` as its pipelines will compile it, so a registration
/// refuses what no frame could draw. wasm32 checks nothing: its frames
/// compile without `naga`'s validator.
///
/// # Errors
/// [`crate::Error::InvalidFragmentShader`] when `naga` rejects the program.
pub fn validate_program(program: &FragmentProgram) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    validate_host_module(&host_module_source(program), program.label())?;
    #[cfg(target_arch = "wasm32")]
    let _ = program;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_host_module(full_wgsl: &str, label: &str) -> Result<()> {
    use wgpu::naga::{
        AddressSpace, ShaderStage,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    let reject = |reason: String| Error::InvalidFragmentShader {
        label: label.to_owned(),
        reason,
    };
    let parsed = wgpu::naga::front::wgsl::parse_str(full_wgsl)
        .map_err(|err| reject(err.emit_to_string(full_wgsl)))?;
    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
    let module_info = validator
        .validate(&parsed)
        .map_err(|err| reject(err.to_string()))?;

    if !parsed.overrides.is_empty() {
        return Err(reject(
            "pipeline-overridable constants are not permitted in FragmentProgram".to_owned(),
        ));
    }
    let expected_entries = [
        ("vs_main", ShaderStage::Vertex),
        ("vs_mesh", ShaderStage::Vertex),
        ("vs_filter", ShaderStage::Vertex),
        ("fs_filter", ShaderStage::Fragment),
        ("fs_main", ShaderStage::Fragment),
    ];
    if parsed.entry_points.len() != expected_entries.len()
        || parsed
            .entry_points
            .iter()
            .zip(expected_entries)
            .any(|(ep, (name, stage))| ep.name != name || ep.stage != stage)
    {
        return Err(reject(
            "unexpected stage entry points in wrapped FragmentProgram module".to_owned(),
        ));
    }

    let mut seen_slots = 0u32;
    let mut viewport_handle = None;
    for (handle, var) in parsed.global_variables.iter() {
        match (var.space, var.binding) {
            (AddressSpace::Private, None) => {}
            (space, Some(binding)) => {
                let slot_bit = match (space, binding.group, binding.binding) {
                    (AddressSpace::Uniform, 0, 0) => {
                        viewport_handle = Some(handle);
                        1u32 << 0
                    }
                    (AddressSpace::Handle, 0, 1) => 1u32 << 1,
                    (AddressSpace::Uniform, 0, 2) => 1u32 << 2,
                    (AddressSpace::Uniform, 1, 0) => 1u32 << 3,
                    (AddressSpace::Handle, 1, b @ 1..=10) => 1u32 << (3 + b),
                    (AddressSpace::Uniform, 2, 0) => 1u32 << 14,
                    _ => {
                        return Err(reject(format!(
                            "undeclared resource binding @group({}) @binding({})",
                            binding.group, binding.binding
                        )));
                    }
                };
                if (seen_slots & slot_bit) != 0 {
                    return Err(reject(format!(
                        "duplicate resource binding @group({}) @binding({})",
                        binding.group, binding.binding
                    )));
                }
                seen_slots |= slot_bit;
            }
            (space, None) => {
                return Err(reject(format!(
                    "disallowed module-scope variable in address space {space:?}"
                )));
            }
        }
    }
    // `@group(0) @binding(0)` (`viewport`) has `ShaderStages::VERTEX` visibility only in
    // `create_viewport_bind_group_layout`, so fragment entry points (`fs_filter` at 3,
    // `fs_main` at 4) must not reference it.
    if let Some(vp) = viewport_handle {
        for idx in [3, 4] {
            let fs_info = module_info.get_entry_point(idx);
            if !fs_info[vp].is_empty() {
                return Err(reject(
                    "fragment stage cannot reference vertex-only @group(0) @binding(0) viewport uniform"
                        .to_owned(),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::{cell::Cell, sync::Arc};

    use flui_painting::paint::{BlendMode, FragmentProgram};

    use super::{
        FragmentProgramPipelines, ImageShaderFlags, MAX_FRAGMENT_PIPELINES, ProgramGeometry,
        ProgramUse,
    };
    use crate::pipelines::{PipelineDevice, set::PipelineSet};

    /// The value of `const name: u32 = <value>u;` in `source`.
    fn wgsl_u32_const(source: &str, name: &str) -> u32 {
        let declaration = format!("const {name}: u32 = ");
        source
            .lines()
            .find_map(|line| line.trim().strip_prefix(declaration.as_str()))
            .and_then(|value| {
                value
                    .trim_end_matches(';')
                    .trim_end_matches('u')
                    .parse()
                    .ok()
            })
            .unwrap_or_else(|| panic!("the shader declares {name}"))
    }

    /// Each bit [`ImageShaderFlags::bits`] packs is the one `image_shader.wgsl`
    /// reads under its name.
    #[test]
    fn image_shader_flags_are_the_shaders() {
        let shader = crate::shaders::IMAGE_SHADER;
        for (name, value) in [
            ("FLAG_MIP_LOD", ImageShaderFlags::MIP_LOD),
            ("FLAG_STANDALONE", ImageShaderFlags::STANDALONE),
            ("FLAG_MESH", ImageShaderFlags::MESH),
            ("FLAG_VERTEX_COLORS", ImageShaderFlags::VERTEX_COLORS),
            ("FLAG_BICUBIC", ImageShaderFlags::BICUBIC),
            ("VERTEX_BLEND_SHIFT", ImageShaderFlags::VERTEX_BLEND_SHIFT),
        ] {
            assert_eq!(wgsl_u32_const(shader, name), value, "{name}");
        }
        let every = ImageShaderFlags {
            mip_lod: true,
            standalone: true,
            mesh: true,
            bicubic: true,
            vertex_blend: Some(13),
        };
        assert_eq!(every.bits(), 1 | 2 | 4 | 8 | 16 | (13 << 8));
        assert_eq!(ImageShaderFlags::default().bits(), 0);
        assert_eq!(
            ImageShaderFlags {
                vertex_blend: Some(0),
                ..ImageShaderFlags::default()
            }
            .bits(),
            8,
            "a vertex blend numbered 0 still sets the colours bit"
        );
    }

    #[test]
    fn fragment_program_cache_evicts_least_recently_used_and_counts_builds() {
        let (device, _queue) = crate::tests::support::test_device_and_queue("FragLRU");
        let gpu = PipelineDevice::uncached(&device);
        let set = PipelineSet::new(gpu, wgpu::TextureFormat::Rgba8Unorm);
        let mut cache = FragmentProgramPipelines::new(
            gpu,
            wgpu::TextureFormat::Rgba8Unorm,
            set.viewport_bind_group_layout(),
            &set.clip_table_bind_group_layout,
        );
        // From here the cache is asked as a frame asks it.
        let builds = Cell::new(0);
        let gpu = PipelineDevice::on_frame(&device, None, &builds);

        let programs: Vec<FragmentProgram> = (0..=MAX_FRAGMENT_PIPELINES)
            .map(|i| {
                FragmentProgram::try_new(
                    format!("prog_{i}"),
                    format!(
                        "fn flui_fragment(coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ \
                         return vec4<f32>({}.0 / 255.0, uv.x, uv.y, 1.0); }}",
                        i % 255
                    ),
                    0,
                )
                .unwrap()
            })
            .collect();

        for p in &programs[..MAX_FRAGMENT_PIPELINES] {
            cache
                .ensure_fragment_program(
                    gpu,
                    p,
                    BlendMode::SrcOver,
                    ProgramGeometry::Quad,
                    ProgramUse::Paint,
                )
                .unwrap();
        }
        assert_eq!(builds.replace(0) as usize, MAX_FRAGMENT_PIPELINES);

        // Touch program 0 so program 1 becomes LRU.
        cache
            .ensure_fragment_program(
                gpu,
                &programs[0],
                BlendMode::SrcOver,
                ProgramGeometry::Quad,
                ProgramUse::Paint,
            )
            .unwrap();
        assert_eq!(builds.replace(0), 0);

        // Insert 129th program: only program 1 should be evicted, not the whole cache!
        cache
            .ensure_fragment_program(
                gpu,
                &programs[MAX_FRAGMENT_PIPELINES],
                BlendMode::SrcOver,
                ProgramGeometry::Quad,
                ProgramUse::Paint,
            )
            .unwrap();
        assert_eq!(builds.replace(0), 1);
        assert_eq!(cache.fragment_pipelines.len(), MAX_FRAGMENT_PIPELINES);

        // Program 0 and program 2..128 must still hit without rebuilding!
        cache
            .ensure_fragment_program(
                gpu,
                &programs[0],
                BlendMode::SrcOver,
                ProgramGeometry::Quad,
                ProgramUse::Paint,
            )
            .unwrap();
        cache
            .ensure_fragment_program(
                gpu,
                &programs[2],
                BlendMode::SrcOver,
                ProgramGeometry::Quad,
                ProgramUse::Paint,
            )
            .unwrap();
        assert_eq!(builds.replace(0), 0);
        let _ = Arc::strong_count(&device);
    }

    /// The names the host declares at module scope around a program: each
    /// `fn`, `struct`, `const`, `var`, `alias` and `override` outside a brace.
    fn host_module_scope_names() -> Vec<String> {
        let host = format!(
            "{}\n{}",
            crate::shaders::FRAGMENT_PROGRAM_PREFIX,
            crate::shaders::FRAGMENT_PROGRAM_SUFFIX,
        );
        let code: String = host
            .lines()
            .map(|line| line.split("//").next().unwrap_or_default())
            .collect::<Vec<&str>>()
            .join("\n");
        let mut names = Vec::new();
        let mut depth = 0usize;
        let mut chars = code.char_indices().peekable();
        let mut declares_next = false;
        let mut in_var_template = 0usize;
        while let Some((start, ch)) = chars.next() {
            match ch {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                '<' if declares_next => in_var_template += 1,
                '>' if in_var_template > 0 => in_var_template -= 1,
                c if c.is_ascii_alphabetic() || c == '_' => {
                    let mut end = start + c.len_utf8();
                    while let Some(&(index, next)) = chars.peek() {
                        if next.is_ascii_alphanumeric() || next == '_' {
                            end = index + next.len_utf8();
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    let word = &code[start..end];
                    if depth != 0 || in_var_template > 0 {
                        continue;
                    }
                    if declares_next {
                        names.push(word.to_owned());
                        declares_next = false;
                    } else {
                        declares_next = matches!(
                            word,
                            "fn" | "struct" | "const" | "var" | "alias" | "override"
                        );
                    }
                }
                _ => {}
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// A program that declares a name the host already declares would fail
    /// in the engine at its first draw; construction refuses it instead, for
    /// every name the host's prelude declares, so a helper added to a shared
    /// include cannot reopen the gap.
    #[test]
    fn a_program_declaring_any_host_name_is_refused_at_construction() {
        // The host's own entry the program calls and the entry it defines.
        const PROGRAM_FACING: [&str; 2] = ["flui_uniform", "flui_fragment"];
        let names = host_module_scope_names();
        assert!(
            names.iter().any(|name| name == "sdRoundedBox") && names.len() > 30,
            "the scan reads the prelude's declarations: {names:?}"
        );
        let mut accepted = Vec::new();
        for name in names
            .iter()
            .filter(|name| !PROGRAM_FACING.contains(&name.as_str()))
        {
            let source = format!(
                "fn {name}() {{}}\n\
                 fn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ return vec4<f32>(uv, 0.0, 1.0); }}"
            );
            match FragmentProgram::try_new("host-name", source, 0) {
                Err(flui_painting::paint::FragmentShaderError::ReservedHostIdentifier {
                    ident,
                }) if ident == *name => {}
                other => accepted.push(format!("{name}: {other:?}")),
            }
        }
        assert!(
            accepted.is_empty(),
            "host names a program may declare: {accepted:#?}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_module_validator_rejects_undeclared_bindings_overrides_and_extra_stages() {
        let valid = format!(
            "{}\nfn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ return vec4<f32>(uv, 0.0, 1.0); }}\n{}",
            crate::shaders::FRAGMENT_PROGRAM_PREFIX,
            crate::shaders::FRAGMENT_PROGRAM_SUFFIX,
        );
        super::validate_host_module(&valid, "valid_prog").expect("host layout slots pass");

        for (label, injected) in [
            (
                "extra_group1_binding1",
                "@group(1) @binding(1) var<uniform> sneak: vec4<f32>;\n\
                 fn flui_fragment(_c: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return sneak; }",
            ),
            (
                "extra_group3",
                "@group(3) @binding(0) var<uniform> sneak: vec4<f32>;\n\
                 fn flui_fragment(_c: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return sneak; }",
            ),
            (
                "storage_buffer",
                "@group(1) @binding(1) var<storage, read> sneak: array<vec4<f32>>;\n\
                 fn flui_fragment(_c: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return sneak[0]; }",
            ),
            (
                "pipeline_override",
                "override sneak_gain: f32 = 1.0;\n\
                 fn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv * sneak_gain, 0.0, 1.0); }",
            ),
            (
                "extra_entry_point",
                "@fragment fn extra_fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }\n\
                 fn flui_fragment(_c: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
            ),
            (
                "fragment_reads_vertex_only_viewport",
                "fn flui_fragment(_c: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(viewport.size, 0.0, 1.0); }",
            ),
        ] {
            let wrapped = format!(
                "{}\n{}\n{}",
                crate::shaders::FRAGMENT_PROGRAM_PREFIX,
                injected,
                crate::shaders::FRAGMENT_PROGRAM_SUFFIX,
            );
            assert!(
                super::validate_host_module(&wrapped, label).is_err(),
                "{label} must be rejected before wgpu pipeline creation"
            );
        }
    }
}
