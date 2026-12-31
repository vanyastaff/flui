//! Pipelines for `Shader::Image(ImageShader)` and `Shader::Fragment(FragmentShader)`.

use std::{num::NonZeroU64, sync::Arc};

use bytemuck::{Pod, Zeroable};
use flui_painting::paint::{
    BlendMode, FilterQuality, FragmentProgram, FragmentShader, ImageShader, TileMode,
    VertexBlendMode,
};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::{SmallVec, smallvec};

use super::registered::ProgramTable;
use super::samplers::Tiling;
use super::variants::{blend_state_for, folded_entry_point, isolation_targets};
use crate::device::{
    built_once::Found,
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::{PipelineDevice, PipelineRequest},
    pipeline_table::{GroupLayout, PipelineLayout},
    samples::{DepthUse, PassDepth},
    shader::Shader,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::error::Error;
use crate::error::Result;
use crate::record::{
    clip_slot::ClipSlot,
    command_ir::TexturedMeshVertex,
    path_tiles::{TileVertex, pages::SHEET_ENTRY},
    stage_geometry::invert_3x3_affine,
};
use crate::resources::{
    texture_cache::{CachedTexture, TexelRoute},
    uniform_pool::{
        GRADIENT_PATCHES_UNIFORM_BYTES, IMAGE_FILL_UNIFORM_BYTES, LINE_MESH_UNIFORM_BYTES,
        MESH_GRADIENT_UNIFORM_BYTES, PROGRAM_HOST_UNIFORM_BYTES,
    },
};
use crate::shaders::keys::{ShaderGeometryKind, UNCLIPPED};

/// GPU uniform block matching `ImageShaderUniforms` in `image_shader.wgsl` (240 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct ImageShaderUniforms {
    pub(crate) bounds: [f32; 4],
    /// The corners of a box, `[unit, x, y, 0]` of a
    /// [`PlacedPath`](crate::record::command_ir::PlacedPath), or of a vertex mesh
    /// [`VertexBlendFactors::factors`].
    pub(crate) corner_radii: [f32; 4],
    pub(crate) corner_radii_y: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    pub(crate) inv_row0: [f32; 4],
    pub(crate) inv_row1: [f32; 4],
    pub(crate) image_meta: [f32; 4],
    pub(crate) flags: [u32; 4],
    pub(crate) clip: ClipSlot,
}

const _: () =
    assert!(std::mem::size_of::<ImageShaderUniforms>() as u64 == IMAGE_FILL_UNIFORM_BYTES);
const _: () = assert!(std::mem::size_of::<FragmentProgramSlot>() == 48);
const _: () = assert!(
    std::mem::size_of::<FragmentProgramHostUniforms>() as u64 == PROGRAM_HOST_UNIFORM_BYTES
);

/// GPU uniform block matching `MeshGradient` in `mesh_gradient.wgsl` (208 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct MeshGradientUniforms {
    pub(crate) transform: [f32; 4],
    /// Where the origin of the mesh's bounds lands, and their size.
    pub(crate) placed: [f32; 4],
    /// The flags, the stop count and the first stop among those of the frame.
    pub(crate) ramp: [u32; 4],
    /// `[box width, box height, opacity, product]`.
    pub(crate) box_and_opacity: [f32; 4],
    pub(crate) geometry: [f32; 4],
    pub(crate) focal: [f32; 4],
    pub(crate) vertex_factors: [f32; 4],
    pub(crate) clip: ClipSlot,
}

const _: () =
    assert!(std::mem::size_of::<MeshGradientUniforms>() as u64 == MESH_GRADIENT_UNIFORM_BYTES);

/// GPU uniform block matching `GradientPatches` in `gradient_patches.wgsl` (176 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct GradientPatchesUniforms {
    pub(crate) transform: [f32; 4],
    /// Where the origin of the points lands, the opacity and which way its sides run round.
    pub(crate) placed: [f32; 4],
    /// The first texel of the points among those of the frame, the points in a row, the steps along
    /// a side of a patch, and the encoding of the colours below the points in a column, `<< 16`.
    pub(crate) grid: [u32; 4],
    pub(crate) low: [f32; 4],
    pub(crate) high: [f32; 4],
    pub(crate) clip: ClipSlot,
}

const _: () = assert!(
    std::mem::size_of::<GradientPatchesUniforms>() as u64 == GRADIENT_PATCHES_UNIFORM_BYTES
);

/// GPU uniform block matching `MeshPen` in `include/mesh_pen.wgsl` (160 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct LineMeshUniforms {
    pub(crate) transform: [f32; 4],
    /// Where the origin of the bounds lands, and that origin.
    pub(crate) placed: [f32; 4],
    /// Premultiplied.
    pub(crate) color: [f32; 4],
    pub(crate) half_width: f32,
    /// How long a pattern is in the mesh, what part of it is a dash, and how many pixels a unit of the
    /// mesh takes; zeros for whole lines and areas.
    pub(crate) pattern: [f32; 3],
    pub(crate) clip: ClipSlot,
}

const _: () = assert!(std::mem::size_of::<LineMeshUniforms>() as u64 == LINE_MESH_UNIFORM_BYTES);

/// The bytes of a point of a line mesh.
pub(crate) const LINE_POINT_BYTES: u64 = 8;

/// The points of a line mesh in four slots, each bound a point after the one before it, so an
/// instance reads the two ends of a segment and the points beside it out of one list. A slot alone
/// cannot: WebGPU refuses an attribute that reaches past the stride. [`LINE_POINT_BUFFERS`] and the lengths
/// at the two ends of the segment, bound in the same way, are what a pattern takes.
const PATTERN_POINT_BUFFERS: &[Option<wgpu::VertexBufferLayout<'static>>; 6] = {
    const fn point(
        attribute: &'static [wgpu::VertexAttribute; 1],
    ) -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: LINE_POINT_BYTES,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: attribute,
        }
    }
    &[
        Some(point(&wgpu::vertex_attr_array![0 => Float32x2])),
        Some(point(&wgpu::vertex_attr_array![1 => Float32x2])),
        Some(point(&wgpu::vertex_attr_array![2 => Float32x2])),
        Some(point(&wgpu::vertex_attr_array![3 => Float32x2])),
        Some(point(&wgpu::vertex_attr_array![4 => Float32x2])),
        Some(point(&wgpu::vertex_attr_array![5 => Float32x2])),
    ]
};

/// The points alone, for whole lines.
const LINE_POINT_BUFFERS: &[Option<wgpu::VertexBufferLayout<'static>>] =
    PATTERN_POINT_BUFFERS.split_at(4).0;

/// The points of an area mesh, which its triangles name.
const AREA_POINT_BUFFERS: &[Option<wgpu::VertexBufferLayout<'static>>] =
    &[Some(wgpu::VertexBufferLayout {
        array_stride: LINE_POINT_BYTES,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x2],
    })];

/// How `blendVertexColor` (`include/vertex_blend.wgsl`) weighs what a mesh's paint is at a pixel,
/// `s`, and its vertex colour, `d`: each Porter-Duff mode is
/// `s * (a + b * d.a) + d * (c + e * s.a)`, and `Modulate` their product.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VertexBlendFactors {
    /// `[a, b, c, e]`.
    pub(crate) factors: [f32; 4],
    pub(crate) product: f32,
}

impl VertexBlendFactors {
    /// The factors of `mode`, and of the paint alone for a mesh without colours.
    pub(crate) const fn of(mode: Option<VertexBlendMode>) -> Self {
        use VertexBlendMode as Mode;
        let factors = match mode {
            Some(Mode::Clear | Mode::Modulate) => [0.0, 0.0, 0.0, 0.0],
            None | Some(Mode::Src) => [1.0, 0.0, 0.0, 0.0],
            Some(Mode::Dst) => [0.0, 0.0, 1.0, 0.0],
            Some(Mode::SrcOver) => [1.0, 0.0, 1.0, -1.0],
            Some(Mode::DstOver) => [1.0, -1.0, 1.0, 0.0],
            Some(Mode::SrcIn) => [0.0, 1.0, 0.0, 0.0],
            Some(Mode::DstIn) => [0.0, 0.0, 0.0, 1.0],
            Some(Mode::SrcOut) => [1.0, -1.0, 0.0, 0.0],
            Some(Mode::DstOut) => [0.0, 0.0, 1.0, -1.0],
            Some(Mode::SrcAtop) => [0.0, 1.0, 1.0, -1.0],
            Some(Mode::DstAtop) => [1.0, -1.0, 0.0, 1.0],
            Some(Mode::Xor) => [1.0, -1.0, 1.0, -1.0],
            Some(Mode::Plus) => [1.0, 0.0, 1.0, 0.0],
        };
        let product = if matches!(mode, Some(Mode::Modulate)) {
            1.0
        } else {
            0.0
        };
        Self { factors, product }
    }
}

/// How a shader reads an image the sampler tiles, packed by [`Self::bits`] into the `TILED_*` bits
/// of `include/tiled_read.wgsl` (`the_bits_of_an_image_read_are_the_shaders`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TiledRead {
    /// The levels of the mip chain read, `0` or `1` for level zero alone (bits 16
    /// to 23).
    mip_levels: u32,
    /// `FilterQuality::None` (`TILED_NEAREST`).
    nearest: bool,
    /// `FilterQuality::High`: the cubic where the draw magnifies
    /// (`TILED_BICUBIC`).
    bicubic: bool,
    /// The texels are not multiplied by their alpha (`TILED_STRAIGHT`).
    straight: bool,
}

impl TiledRead {
    const NEAREST: u32 = 1;
    const BICUBIC: u32 = 4;
    const STRAIGHT: u32 = 8;
    const MIP_LEVELS_SHIFT: u32 = 16;

    /// The read `shader` asks of its image `loaded`.
    pub(crate) fn of(shader: &ImageShader, loaded: &CachedTexture) -> Self {
        let quality = shader.filter_quality;
        Self {
            // A `KTX2` image keeps its own levels at every quality, so the quality, not the level
            // count, decides whether they are read.
            mip_levels: if Self::reads_levels(shader) {
                loaded.mip_count
            } else {
                0
            },
            nearest: quality == Some(FilterQuality::None),
            bicubic: quality == Some(FilterQuality::High),
            straight: loaded.route() == TexelRoute::Walked,
        }
    }

    /// Whether `shader` reads the levels of its image's chain.
    pub(crate) fn reads_levels(shader: &ImageShader) -> bool {
        matches!(
            shader.filter_quality,
            Some(FilterQuality::Medium | FilterQuality::High)
        )
    }

    /// The packed bits.
    pub(crate) fn bits(self) -> u32 {
        flag(self.nearest, Self::NEAREST)
            | flag(self.bicubic, Self::BICUBIC)
            | flag(self.straight, Self::STRAIGHT)
            | (self.mip_levels << Self::MIP_LEVELS_SHIFT)
    }
}

const fn flag(set: bool, bit: u32) -> u32 {
    if set { bit } else { 0 }
}

/// What `ImageShaderUniforms::flags[3]` tells `image_shader.wgsl`: the `TILED_*` bits of the read
/// and the `FLAG_*` bits the shader declares (`the_bits_of_an_image_read_are_the_shaders`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImageShaderFlags {
    pub(crate) read: TiledRead,
    /// The image has a range (`FLAG_RANGED`).
    pub(crate) ranged: bool,
    /// The vertex colours combine with the sample (`FLAG_VERTEX_COLORS`).
    pub(crate) vertex_colors: bool,
}

impl ImageShaderFlags {
    const VERTEX_COLORS: u32 = 2;
    const RANGED: u32 = 16;

    /// The packed bits.
    pub(crate) fn bits(self) -> u32 {
        self.read.bits()
            | flag(self.ranged, Self::RANGED)
            | flag(self.vertex_colors, Self::VERTEX_COLORS)
    }
}

/// The number a shader knows `mode` by: `include/tiled_read.wgsl` takes away what lies past a decal,
/// and the sampler does the others.
pub(crate) const fn tile_code(mode: TileMode) -> u32 {
    match mode {
        TileMode::Clamp => 0,
        TileMode::Repeat => 1,
        TileMode::Mirror => 2,
        TileMode::Decal => 3,
    }
}

/// Per-slot image metadata in [`FragmentProgramHostUniforms`] (48 bytes, ADR-0564 §1).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct FragmentProgramSlot {
    /// Inverse 2×3 affine transform row 0 (`[m00, m01, tx, 0]`) applied to slot `uv`.
    inv_row0: [f32; 4],
    /// Inverse 2×3 affine transform row 1 (`[m10, m11, ty, 0]`) applied to slot `uv`.
    inv_row1: [f32; 4],
    /// `[tile_x, tile_y, bits, 0]`: [`Self::BOUND`] and those of [`TiledRead`].
    meta: [u32; 4],
}

impl FragmentProgramSlot {
    /// `SLOT_BOUND` of `fragment_program_host.wgsl`.
    const BOUND: u32 = 2;

    /// The slot that holds the image `loaded` of `shader`.
    pub(crate) fn of(shader: &ImageShader, loaded: &CachedTexture) -> Self {
        let (inv_row0, inv_row1) = invert_3x3_affine(shader.transform);
        Self {
            inv_row0,
            inv_row1,
            meta: [
                tile_code(shader.tile_mode_x),
                tile_code(shader.tile_mode_y),
                Self::BOUND | TiledRead::of(shader, loaded).bits(),
                0,
            ],
        }
    }
}

/// GPU uniform block matching `FragmentProgramHost` in `fragment_program_host.wgsl` (4512 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct FragmentProgramHostUniforms {
    pub(crate) bounds: [f32; 4],
    /// The corners of a box, `[unit, x, y, 0]` of a
    /// [`PlacedPath`](crate::record::command_ir::PlacedPath), or of a vertex mesh
    /// [`VertexBlendFactors::factors`].
    pub(crate) corner_radii: [f32; 4],
    pub(crate) corner_radii_y: [f32; 4],
    pub(crate) transform: [f32; 4],
    pub(crate) transform_translate: [f32; 4],
    /// The box `uv` spans, from the origin of `bounds`; of a rounded box and of a mask alone.
    pub(crate) uv_box: [f32; 4],
    pub(crate) paint_meta: [f32; 4],
    /// `[0, rows, use, 0]`: how many of `rows` are the draw's, and what it draws
    /// ([`Self::FOR_MESH`] and the like).
    pub(crate) flags: [u32; 4],
    pub(crate) clip: ClipSlot,
    pub(crate) slots: [FragmentProgramSlot; 4],
    rows: [[f32; 4]; FragmentProgramHostUniforms::ROWS],
}

impl FragmentProgramHostUniforms {
    /// The most rows a program is given.
    const ROWS: usize = 256;

    /// A paint over the rounded box of its bounds.
    pub(crate) const FOR_BOX: u32 = 0;
    /// A paint over triangles.
    pub(crate) const FOR_MESH: u32 = 1;
    /// An image filter.
    pub(crate) const FOR_FILTER: u32 = 2;
    /// A shader mask.
    pub(crate) const FOR_MASK: u32 = 3;

    /// The block of a draw that is `used` this way, with the rows `shader` sets and nothing else.
    pub(crate) fn of(shader: &FragmentShader, used: u32) -> Self {
        let mut host = Self::zeroed();
        let bytes = shader.uniform_bytes();
        let rows: &mut [u8] = bytemuck::cast_slice_mut(&mut host.rows);
        let held = bytes.len().min(rows.len());
        rows[..held].copy_from_slice(&bytes[..held]);
        host.flags = [0, held.div_ceil(16) as u32, used, 0];
        host
    }

    /// The block up to its last row in use: the shader reads no further.
    pub(crate) fn written(&self) -> &[u8] {
        let unused = (Self::ROWS - self.flags[1] as usize) * std::mem::size_of::<[f32; 4]>();
        let block = bytemuck::bytes_of(self);
        &block[..block.len() - unused]
    }
}

/// The textures of a program: at each odd binding one of its four images, then the input of a
/// filter, and after each the sampler it is read by.
const PROGRAM_TEXTURES: [wgpu::BindGroupLayoutEntry; 10] = {
    let mut entries = [wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }; 10];
    let mut place = 0;
    while place < entries.len() {
        entries[place].binding = place as u32 + 1;
        if place.is_multiple_of(2) {
            entries[place].ty = wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            };
        }
        place += 1;
    }
    entries
};

/// Maximum compiled user `FragmentProgram` pipelines retained before LRU eviction.
const MAX_FRAGMENT_PIPELINES: usize = 128;

/// Positions alone.
const MESH_VERTEX_BUFFERS: &[Option<wgpu::VertexBufferLayout<'static>>] =
    &[Some(wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x2],
    })];

/// A [`TexturedMeshVertex`]: its unit position, the point the shader is
/// read at and its colour.
const TEXTURED_MESH_VERTEX_BUFFERS: &[Option<wgpu::VertexBufferLayout<'static>>] =
    &[Some(wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<TexturedMeshVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
    })];

/// The corners of the tiles of a path.
const TILE_VERTEX_BUFFERS: &[Option<wgpu::VertexBufferLayout<'static>>] =
    &[Some(TileVertex::layout())];

/// What a fragment program's pipeline draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProgramGeometry {
    /// Six vertices of the bounds (`vs_main`), depth-free.
    Quad,
    /// Positions in the bounds (`vs_mesh`), depth-free (filled mesh).
    Mesh,
    /// The tiles of a path, filled or stroked (`vs_tiles` of `fragment_program_tiles.wgsl`),
    /// depth-free: none of them overlap.
    Tiles,
    /// Stroked positions in the bounds (`vs_mesh`), with single-coverage
    /// `Depth16Unorm` (`Greater`, write on, ADR-0481 §4).
    StrokedMesh,
    /// The vertices of a `draw_vertices`, each with a `uv` and a colour (`vs_textured_mesh` of
    /// `fragment_program_vertices.wgsl`), depth-free.
    VertexMesh,
}

impl ProgramGeometry {
    pub(crate) const fn kind(self) -> ShaderGeometryKind {
        match self {
            Self::Quad => ShaderGeometryKind::Quad,
            Self::Mesh | Self::StrokedMesh => ShaderGeometryKind::Mesh,
            Self::Tiles => ShaderGeometryKind::Tiles,
            Self::VertexMesh => ShaderGeometryKind::TexturedMesh,
        }
    }

    const fn depth(self) -> PassDepth {
        match self {
            Self::Quad | Self::Mesh | Self::Tiles | Self::VertexMesh => PassDepth::None,
            Self::StrokedMesh => PassDepth::SingleCoverage,
        }
    }

    /// The module of the program it is drawn from.
    pub(crate) const fn module(self) -> ProgramModule {
        match self {
            Self::Quad | Self::Mesh | Self::StrokedMesh => ProgramModule::Shape,
            Self::Tiles => ProgramModule::Tiles,
            Self::VertexMesh => ProgramModule::Vertices,
        }
    }

    /// The geometry a fragment program draws `kind` as.
    pub(crate) const fn from_kind(kind: ShaderGeometryKind, depth_use: DepthUse) -> Self {
        match (kind, depth_use) {
            (ShaderGeometryKind::Quad, _) => Self::Quad,
            (ShaderGeometryKind::Mesh, DepthUse::Absent | DepthUse::Occluders) => Self::Mesh,
            (ShaderGeometryKind::Mesh, DepthUse::Strokes) => Self::StrokedMesh,
            (ShaderGeometryKind::Tiles, _) => Self::Tiles,
            (ShaderGeometryKind::TexturedMesh, _) => Self::VertexMesh,
        }
    }
}

/// Which of its modules a program is compiled into: the tiles of a path alone pay for their pieces,
/// and a vertex mesh for its colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProgramModule {
    /// Any use but the others'.
    Shape,
    /// The tiles of a path.
    Tiles,
    /// A vertex mesh.
    Vertices,
}

const fn shader_geometry_entry_point(kind: ShaderGeometryKind) -> &'static str {
    match kind {
        ShaderGeometryKind::Quad => "vs_main",
        ShaderGeometryKind::Mesh => "vs_mesh",
        ShaderGeometryKind::Tiles => "vs_tiles",
        ShaderGeometryKind::TexturedMesh => "vs_textured_mesh",
    }
}

const fn shader_geometry_vertex_buffers(
    kind: ShaderGeometryKind,
) -> &'static [Option<wgpu::VertexBufferLayout<'static>>] {
    match kind {
        ShaderGeometryKind::Quad => &[],
        ShaderGeometryKind::Mesh => MESH_VERTEX_BUFFERS,
        ShaderGeometryKind::Tiles => TILE_VERTEX_BUFFERS,
        ShaderGeometryKind::TexturedMesh => TEXTURED_MESH_VERTEX_BUFFERS,
    }
}

#[derive(Clone)]
struct CachedFragmentPipeline {
    pipeline: wgpu::RenderPipeline,
    /// The program's, which every pipeline of the program here and of its module is created from.
    shader: Shader,
    last_used: u64,
}

/// Pipelines and layouts for `Shader::Image` and `Shader::Fragment`.
#[derive(Clone)]
pub(crate) struct FragmentProgramPipelines {
    surface_format: wgpu::TextureFormat,
    /// Group 1 of an image shader: an image's own texture, sampler and range.
    pub(crate) image_textures: GroupLayout,
    /// Group 2 of an image shader, [`ImageShaderUniforms`].
    pub(crate) image_block: GroupLayout,
    image_pipe_layout: PipelineLayout,
    /// [`Self::image_pipe_layout`] with the sheet of a path's pieces at group 3.
    image_tiles_pipe_layout: PipelineLayout,
    image_shader_pipelines:
        FxHashMap<(FillOutput, ShaderGeometryKind, DepthUse), wgpu::RenderPipeline>,
    /// Group 2 of a gradient over a vertex mesh, [`MeshGradientUniforms`].
    pub(crate) mesh_gradient_block: GroupLayout,
    mesh_gradient_pipe_layout: PipelineLayout,
    mesh_gradient_pipelines: FxHashMap<FillOutput, wgpu::RenderPipeline>,
    /// Group 2 of a gradient over a grid of points, [`GradientPatchesUniforms`].
    pub(crate) gradient_patches_block: GroupLayout,
    gradient_patches_pipe_layout: PipelineLayout,
    gradient_patches_pipelines: FxHashMap<FillOutput, wgpu::RenderPipeline>,
    /// Group 2 of the lines and of the areas of a mesh, [`LineMeshUniforms`]; group 1 is empty.
    pub(crate) line_mesh_block: GroupLayout,
    line_mesh_pipe_layout: PipelineLayout,
    /// By what they leave, and whether they draw by a pattern.
    line_mesh_pipelines: FxHashMap<(FillOutput, bool), wgpu::RenderPipeline>,
    area_mesh_pipelines: FxHashMap<FillOutput, wgpu::RenderPipeline>,
    /// The samplers image shaders were drawn with.
    tiling_samplers: FxHashMap<Tiling, wgpu::Sampler>,
    pub(crate) linear_sampler: wgpu::Sampler,
    pub(crate) nearest_sampler: wgpu::Sampler,

    /// Group 1 of a program: its four images and the input of a filter.
    pub(crate) program_textures: GroupLayout,
    /// Group 2 of a program, [`FragmentProgramHostUniforms`].
    pub(crate) program_block: GroupLayout,
    program_pipe_layout: PipelineLayout,
    /// [`Self::program_pipe_layout`] with the sheet of a path's pieces at group 3.
    program_tiles_pipe_layout: PipelineLayout,
    /// Shared 1×1 transparent RGBA8 texture bound for unbound image slots and
    /// non-filter `flui_input_tex` (ADR-0467 §1).
    pub(crate) transparent_1x1_view: wgpu::TextureView,
    fragment_pipelines: FxHashMap<ProgramPipelineKey, CachedFragmentPipeline>,
    access_serial: u64,
    /// The programs the context registered and what the device has built of
    /// them (ADR-0513 §5).
    programs: ProgramTable,
    /// The version of `programs` that `wanted` and `registered` follow.
    seen: Option<u64>,
    /// The pipelines the registered programs ask for: `registered` holds
    /// these and no other.
    wanted: Arc<FxHashSet<ProgramPipelineKey>>,
    /// The pipelines of `wanted` this set has drawn with or built: neither
    /// the bound of `fragment_pipelines` nor a memory trim lets one go, only
    /// a registration that no longer asks for it.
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

/// What the pipeline of a shader fill leaves of a pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FillOutput {
    /// Its colour with the coverage folded into the alpha, blended onto the target by this mode,
    /// which a blend state expresses.
    Folded(BlendMode),
    /// `Folded` under `SrcOver` where nothing but its scissor cuts it, by a shader with no clip
    /// ([`UNCLIPPED`]).
    UnclippedOver,
    /// Its colour and its coverage apart, for the composite that blends them onto a target
    /// (`replay::portable_coverage`).
    Isolated,
}

impl FillOutput {
    /// What a fill of `mode` leaves.
    pub(crate) fn of(mode: BlendMode) -> Self {
        if crate::shaders::keys::coverage_must_not_fold(mode) {
            Self::Isolated
        } else {
            Self::of_whole_pixels(mode)
        }
    }

    /// What a fill of `mode` leaves where it covers every pixel it writes whole.
    pub(crate) const fn of_whole_pixels(mode: BlendMode) -> Self {
        Self::Folded(mode)
    }

    /// What a fill of `mode` that nothing but its scissor cuts leaves, where it has a pipeline of its own:
    /// a box under `SrcOver` does. A path or a mesh of a caller's does not: they are seldom large, and each
    /// program would compile more.
    pub(crate) fn unclipped(mode: BlendMode, geometry: ShaderGeometryKind) -> Option<Self> {
        (mode == BlendMode::SrcOver && geometry == ShaderGeometryKind::Quad)
            .then_some(Self::UnclippedOver)
    }

    /// Everything a fill of `mode` over `geometry` may leave: the pixels a mesh covers are not
    /// told to be whole.
    pub(crate) fn all_of(mode: BlendMode, geometry: ShaderGeometryKind) -> SmallVec<[Self; 2]> {
        let output = Self::of(mode);
        // First in the warm-up: most boxes are cut by their scissor alone.
        let mut outputs: SmallVec<_> = Self::unclipped(mode, geometry).into_iter().collect();
        outputs.push(output);
        if geometry == ShaderGeometryKind::Quad && output == Self::Isolated {
            outputs.push(Self::of_whole_pixels(mode));
        }
        outputs
    }

    /// The entry point that leaves it in a target of `format`.
    fn entry_point(self, format: wgpu::TextureFormat) -> &'static str {
        match self {
            Self::Folded(mode) => folded_entry_point(mode, format),
            Self::UnclippedOver => folded_entry_point(BlendMode::SrcOver, format),
            Self::Isolated => "fs_isolated",
        }
    }

    /// The constants of the fragment stage that leaves it.
    const fn constants(self) -> &'static [(&'static str, f64)] {
        match self {
            Self::UnclippedOver => UNCLIPPED,
            Self::Folded(_) | Self::Isolated => &[],
        }
    }
}

/// A fragment program's pipeline: the program's id, what a draw leaves, the geometry it fills,
/// and its use (ADR-0467 §3).
pub(crate) type ProgramPipelineKey = (u64, FillOutput, ProgramGeometry, ProgramUse);

impl FragmentProgramPipelines {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport_layout: &GroupLayout,
        programs: &ProgramTable,
    ) -> Self {
        let device = gpu.device();

        // Images and programs bind their textures at group 1, which many draws share, and what
        // is one draw's own at group 2, a block of the uniform ring (`RingBlock`).
        let block = |label, size| {
            gpu.bind_group_layout(
                label,
                &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(size),
                    },
                    count: None,
                }],
            )
        };
        let image_textures = super::textures::texture_bind_group_layout(gpu);
        let image_block = block("FLUI Image Fill Layout", IMAGE_FILL_UNIFORM_BYTES);
        let sheet = gpu.bind_group_layout("Path Tile Sheet Layout", &[SHEET_ENTRY]);
        let image_pipe_layout = gpu.pipeline_layout(
            "FLUI ImageShader Pipeline Layout",
            &[viewport_layout, &image_textures, &image_block].map(Some),
        );
        let image_tiles_pipe_layout = gpu.pipeline_layout(
            "FLUI ImageShader Tiles Pipeline Layout",
            &[viewport_layout, &image_textures, &image_block, &sheet].map(Some),
        );

        // A gradient over a vertex mesh reads its stops at group 1, those of every gradient of
        // the frame.
        let mesh_gradient_block = block("FLUI Mesh Gradient Layout", MESH_GRADIENT_UNIFORM_BYTES);
        let gradient_stops = super::effects::gradient_bind_group_layout(gpu);
        let mesh_gradient_pipe_layout = gpu.pipeline_layout(
            "FLUI Mesh Gradient Pipeline Layout",
            &[viewport_layout, &gradient_stops, &mesh_gradient_block].map(Some),
        );
        let gradient_patches_block = block(
            "FLUI Gradient Patches Layout",
            GRADIENT_PATCHES_UNIFORM_BYTES,
        );
        let gradient_patches_pipe_layout = gpu.pipeline_layout(
            "FLUI Gradient Patches Pipeline Layout",
            &[viewport_layout, &gradient_stops, &gradient_patches_block].map(Some),
        );
        let line_mesh_block = block("FLUI Line Mesh Layout", LINE_MESH_UNIFORM_BYTES);
        let line_mesh_pipe_layout = gpu.pipeline_layout(
            "FLUI Line Mesh Pipeline Layout",
            &[Some(viewport_layout), None, Some(&line_mesh_block)],
        );

        let program_textures =
            gpu.bind_group_layout("FLUI FragmentProgram Textures Layout", &PROGRAM_TEXTURES);
        let program_block = block(
            "FLUI FragmentProgram Host Layout",
            PROGRAM_HOST_UNIFORM_BYTES,
        );
        let program_pipe_layout = gpu.pipeline_layout(
            "FLUI FragmentProgram Pipeline Layout",
            &[viewport_layout, &program_textures, &program_block].map(Some),
        );
        let program_tiles_pipe_layout = gpu.pipeline_layout(
            "FLUI FragmentProgram Tiles Pipeline Layout",
            &[viewport_layout, &program_textures, &program_block, &sheet].map(Some),
        );

        let linear_sampler = device.create_sampler(&super::samplers::LINEAR);
        let nearest_sampler = device.create_sampler(&super::samplers::NEAREST);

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
            image_textures,
            image_block,
            image_pipe_layout,
            image_tiles_pipe_layout,
            image_shader_pipelines: FxHashMap::default(),
            mesh_gradient_block,
            mesh_gradient_pipe_layout,
            mesh_gradient_pipelines: FxHashMap::default(),
            gradient_patches_block,
            gradient_patches_pipe_layout,
            gradient_patches_pipelines: FxHashMap::default(),
            line_mesh_block,
            line_mesh_pipe_layout,
            line_mesh_pipelines: FxHashMap::default(),
            area_mesh_pipelines: FxHashMap::default(),
            tiling_samplers: FxHashMap::default(),
            linear_sampler,
            nearest_sampler,
            program_textures,
            program_block,
            program_pipe_layout,
            program_tiles_pipe_layout,
            transparent_1x1_view,
            fragment_pipelines: FxHashMap::default(),
            access_serial: 0,
            programs: programs.clone(),
            seen: None,
            wanted: Arc::default(),
            registered: FxHashMap::default(),
        }
    }

    /// The sampler that tiles an image shader's image.
    pub(crate) fn tiling_sampler(
        &mut self,
        device: &wgpu::Device,
        tiling: Tiling,
    ) -> &wgpu::Sampler {
        self.tiling_samplers
            .entry(tiling)
            .or_insert_with(|| device.create_sampler(&tiling.sampler()))
    }

    /// The pipeline that draws an image shader over `geometry`, leaving `output`.
    pub(crate) fn image_shader(
        &mut self,
        gpu: PipelineDevice<'_>,
        output: FillOutput,
        geometry: ShaderGeometryKind,
        depth_use: DepthUse,
    ) -> &wgpu::RenderPipeline {
        let (text, layout) = match geometry {
            ShaderGeometryKind::Tiles => (
                crate::shaders::IMAGE_SHADER_TILES,
                &self.image_tiles_pipe_layout,
            ),
            ShaderGeometryKind::Quad
            | ShaderGeometryKind::Mesh
            | ShaderGeometryKind::TexturedMesh => {
                (crate::shaders::IMAGE_SHADER, &self.image_pipe_layout)
            }
        };
        self.image_shader_pipelines
            .entry((output, geometry, depth_use))
            .or_insert_with(|| {
                let shader = gpu.shader("FLUI ImageShader Module", text);
                let targets = fill_targets(self.surface_format, output);
                let mut descriptor = fill_descriptor(
                    "FLUI ImageShader Pipeline",
                    &shader,
                    output,
                    self.surface_format,
                    &targets,
                    geometry,
                    PassDepth::single_coverage(depth_use),
                );
                let constants = [image_fill_constants(geometry), output.constants()].concat();
                descriptor.fragment = descriptor
                    .fragment
                    .map(|(stage, targets)| (stage.with_constants(&constants), targets));
                gpu.render_pipeline(layout, &descriptor)
            })
    }

    /// The pipeline that draws a gradient over a vertex mesh, leaving `output`.
    pub(crate) fn mesh_gradient(
        &mut self,
        gpu: PipelineDevice<'_>,
        output: FillOutput,
    ) -> &wgpu::RenderPipeline {
        self.mesh_gradient_pipelines
            .entry(output)
            .or_insert_with(|| {
                let shader = gpu.shader("FLUI Mesh Gradient Module", crate::shaders::MESH_GRADIENT);
                gpu.render_pipeline(
                    &self.mesh_gradient_pipe_layout,
                    &fill_descriptor(
                        "FLUI Mesh Gradient Pipeline",
                        &shader,
                        output,
                        self.surface_format,
                        &fill_targets(self.surface_format, output),
                        ShaderGeometryKind::TexturedMesh,
                        PassDepth::None,
                    ),
                )
            })
    }

    /// The pipeline that draws the patches of a gradient over a grid of points, leaving `output`.
    pub(crate) fn gradient_patches(
        &mut self,
        gpu: PipelineDevice<'_>,
        output: FillOutput,
    ) -> &wgpu::RenderPipeline {
        self.gradient_patches_pipelines
            .entry(output)
            .or_insert_with(|| {
                let shader = gpu.shader(
                    "FLUI Gradient Patches Module",
                    crate::shaders::GRADIENT_PATCHES,
                );
                let entry = output.entry_point(self.surface_format);
                let targets = fill_targets(self.surface_format, output);
                gpu.render_pipeline(
                    &self.gradient_patches_pipe_layout,
                    &PipelineDescriptor {
                        label: "FLUI Gradient Patches Pipeline",
                        vertex: Stage::new(&shader, "vs_patches"),
                        buffers: &[],
                        fragment: Some((
                            Stage::new(&shader, entry).with_constants(output.constants()),
                            &targets,
                        )),
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::TriangleStrip,
                            ..wgpu::PrimitiveState::default()
                        },
                        depth_stencil: None,
                        multisample: wgpu::MultisampleState::default(),
                    },
                )
            })
    }

    /// The pipeline that draws the segments of a line mesh, whole or by a pattern, leaving `output`.
    pub(crate) fn line_mesh(
        &mut self,
        gpu: PipelineDevice<'_>,
        output: FillOutput,
        by_pattern: bool,
    ) -> &wgpu::RenderPipeline {
        let key = (output, by_pattern);
        self.line_mesh_pipelines.entry(key).or_insert_with(|| {
            let (label, shader, buffers) = if by_pattern {
                (
                    "FLUI Line Pattern Pipeline",
                    gpu.shader("FLUI Line Pattern Module", crate::shaders::LINE_PATTERN),
                    PATTERN_POINT_BUFFERS.as_slice(),
                )
            } else {
                (
                    "FLUI Line Mesh Pipeline",
                    gpu.shader("FLUI Line Mesh Module", crate::shaders::LINE_MESH),
                    LINE_POINT_BUFFERS,
                )
            };
            let entry = output.entry_point(self.surface_format);
            let targets = fill_targets(self.surface_format, output);
            gpu.render_pipeline(
                &self.line_mesh_pipe_layout,
                &PipelineDescriptor {
                    label,
                    vertex: Stage::new(&shader, "vs_segment"),
                    buffers,
                    fragment: Some((
                        Stage::new(&shader, entry).with_constants(output.constants()),
                        &targets,
                    )),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        ..wgpu::PrimitiveState::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                },
            )
        })
    }

    /// The pipeline that draws the triangles of an area mesh, leaving `output`.
    pub(crate) fn area_mesh(
        &mut self,
        gpu: PipelineDevice<'_>,
        output: FillOutput,
    ) -> &wgpu::RenderPipeline {
        self.area_mesh_pipelines.entry(output).or_insert_with(|| {
            let shader = gpu.shader("FLUI Area Mesh Module", crate::shaders::AREA_MESH);
            let entry = output.entry_point(self.surface_format);
            let targets = fill_targets(self.surface_format, output);
            gpu.render_pipeline(
                &self.line_mesh_pipe_layout,
                &PipelineDescriptor {
                    label: "FLUI Area Mesh Pipeline",
                    vertex: Stage::new(&shader, "vs_area"),
                    buffers: AREA_POINT_BUFFERS,
                    fragment: Some((
                        Stage::new(&shader, entry).with_constants(output.constants()),
                        &targets,
                    )),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                },
            )
        })
    }

    /// The pipeline that draws `program` over `geometry` as `program_use`, leaving `output`: the
    /// one kept with the program's registration, or one of this cache's own, which validates the
    /// program and lets the least recently used go past [`MAX_FRAGMENT_PIPELINES`].
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`] when `naga` rejects a program nobody
    /// registered.
    pub(crate) fn fragment_program(
        &mut self,
        gpu: PipelineDevice<'_>,
        program: &FragmentProgram,
        output: FillOutput,
        geometry: ProgramGeometry,
        program_use: ProgramUse,
    ) -> Result<&wgpu::RenderPipeline> {
        let key = (program.id().get(), output, geometry, program_use);
        if self.find_registered(gpu, key) {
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
            let request = gpu.request(program.label());
            let mut of_program = self.fragment_pipelines.iter();
            let shader = if let Some((_, held)) =
                of_program.find(|(held, _)| held.0 == key.0 && held.2.module() == geometry.module())
            {
                held.shader.clone()
            } else {
                validate_program(program)?;
                program_shader(program, geometry.module())
            };
            let pipeline = create_program_pipeline(
                &request,
                program,
                &shader,
                self.program_layout(geometry),
                self.surface_format,
                key,
            );
            self.fragment_pipelines.insert(
                key,
                CachedFragmentPipeline {
                    pipeline,
                    shader,
                    last_used: serial,
                },
            );
            request.answered(Found::Built);
        }

        let entry = self
            .fragment_pipelines
            .get_mut(&key)
            .expect("BUG: fragment program pipeline just inserted");
        entry.last_used = serial;
        Ok(&entry.pipeline)
    }

    fn program_layout(&self, geometry: ProgramGeometry) -> &PipelineLayout {
        match geometry.module() {
            ProgramModule::Tiles => &self.program_tiles_pipe_layout,
            ProgramModule::Shape | ProgramModule::Vertices => &self.program_pipe_layout,
        }
    }

    /// Finds the pipeline a registered program asks for, and answers whether
    /// this set holds it now: not where no registration asks for `key`.
    pub(crate) fn find_registered(
        &mut self,
        gpu: PipelineDevice<'_>,
        key: ProgramPipelineKey,
    ) -> bool {
        self.follow_registrations();
        if self.registered.contains_key(&key) {
            return true;
        }
        if !self.wanted.contains(&key) {
            return false;
        }
        let Some(pipeline) =
            self.programs
                .find(gpu, self.surface_format, self.program_layout(key.2), key)
        else {
            return false;
        };
        self.registered.insert(key, pipeline);
        true
    }

    /// Takes up what the registered programs ask for since the last look:
    /// the pipelines no registration asks for any more go, and one that this
    /// cache built before its program was registered becomes the
    /// registration's.
    pub(crate) fn follow_registrations(&mut self) {
        if self.seen == Some(self.programs.version()) {
            return;
        }
        let (version, wanted) = self.programs.wanted();
        self.registered.retain(|key, _| wanted.contains(key));
        for (key, cached) in self
            .fragment_pipelines
            .extract_if(|key, _| wanted.contains(key))
        {
            self.programs
                .offer(self.surface_format, key, cached.pipeline);
        }
        self.wanted = wanted;
        self.seen = Some(version);
    }

    /// Lets go of the pipelines of the programs nobody registered, the
    /// bounded cache a frame fills; the registered ones stay.
    pub(crate) fn reclaim(&mut self) {
        self.fragment_pipelines.clear();
    }

    /// How many pipelines of an application's programs this set holds.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn program_pipelines(&self) -> usize {
        self.fragment_pipelines.len() + self.registered.len()
    }
}

/// The colour targets of a fill that leaves `output`.
fn fill_targets(
    format: wgpu::TextureFormat,
    output: FillOutput,
) -> SmallVec<[Option<wgpu::ColorTargetState>; 2]> {
    match output {
        FillOutput::Folded(mode) => smallvec![Some(wgpu::ColorTargetState {
            format,
            blend: Some(
                blend_state_for(mode)
                    .expect("BUG: a fill folds its coverage under a fixed-function mode alone"),
            ),
            write_mask: wgpu::ColorWrites::ALL,
        })],
        FillOutput::UnclippedOver => fill_targets(format, FillOutput::Folded(BlendMode::SrcOver)),
        FillOutput::Isolated => isolation_targets(format).into_iter().collect(),
    }
}

/// A pipeline that fills `geometry` with what `shader`, an image shader's or an application's
/// program, leaves as `output` in `targets`.
fn fill_descriptor<'a>(
    label: &'a str,
    shader: &'a Shader,
    output: FillOutput,
    format: wgpu::TextureFormat,
    targets: &'a [Option<wgpu::ColorTargetState>],
    geometry: ShaderGeometryKind,
    depth: PassDepth,
) -> PipelineDescriptor<'a> {
    PipelineDescriptor {
        label,
        vertex: Stage::new(shader, shader_geometry_entry_point(geometry)),
        buffers: shader_geometry_vertex_buffers(geometry),
        fragment: Some((
            Stage::new(shader, output.entry_point(format)).with_constants(output.constants()),
            targets,
        )),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: depth.state(),
        multisample: wgpu::MultisampleState::default(),
    }
}

/// The overrides of `image_shader_shape.wgsl` for a pipeline that fills `geometry`: a card weighs
/// the registers of a branch it never takes, so what `geometry` cannot need is compiled out. The
/// piece of a path's tiles has none.
const fn image_fill_constants(geometry: ShaderGeometryKind) -> &'static [(&'static str, f64)] {
    match geometry {
        ShaderGeometryKind::Quad => &[("cut_by_box", 1.0), ("may_have_vertex_colors", 0.0)],
        ShaderGeometryKind::Mesh => &[("cut_by_box", 0.0), ("may_have_vertex_colors", 0.0)],
        ShaderGeometryKind::TexturedMesh => &[("cut_by_box", 0.0), ("may_have_vertex_colors", 1.0)],
        ShaderGeometryKind::Tiles => &[],
    }
}

/// The `module` of `program`, between the host's prefix and suffix. It goes with whoever holds it,
/// never into the table of the engine's own.
pub(super) fn program_shader(program: &FragmentProgram, module: ProgramModule) -> Shader {
    Shader::of_program(program.label(), host_module_source(program, module))
}

/// Creates the pipeline of `key` over `format` from the program's `shader`.
pub(super) fn create_program_pipeline(
    request: &PipelineRequest<'_>,
    program: &FragmentProgram,
    shader: &Shader,
    layout: &PipelineLayout,
    format: wgpu::TextureFormat,
    (_, output, geometry, program_use): ProgramPipelineKey,
) -> wgpu::RenderPipeline {
    match program_use {
        ProgramUse::Filter => request.create(
            layout,
            &PipelineDescriptor {
                label: program.label(),
                vertex: Stage::new(shader, "vs_filter"),
                buffers: &[],
                fragment: Some((
                    Stage::new(shader, "fs_filter"),
                    &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                )),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
            },
        ),
        ProgramUse::Paint | ProgramUse::Mask => request.create(
            layout,
            &fill_descriptor(
                program.label(),
                shader,
                output,
                format,
                &fill_targets(format, output),
                geometry.kind(),
                geometry.depth(),
            ),
        ),
    }
}

/// `program`'s WGSL between the prefix of `module` and the host's suffix: what its pipelines
/// compile.
fn host_module_source(program: &FragmentProgram, module: ProgramModule) -> String {
    let prefix = match module {
        ProgramModule::Shape => crate::shaders::FRAGMENT_PROGRAM_PREFIX,
        ProgramModule::Tiles => crate::shaders::FRAGMENT_PROGRAM_TILES_PREFIX,
        ProgramModule::Vertices => crate::shaders::FRAGMENT_PROGRAM_VERTICES_PREFIX,
    };
    format!(
        "{prefix}\n{}\n{}",
        program.wgsl_source(),
        crate::shaders::FRAGMENT_PROGRAM_SUFFIX,
    )
}

/// Checks `program` as its pipelines will compile it, so a registration
/// refuses what no frame could draw. wasm32 checks nothing: its frames
/// compile without `naga`'s validator.
///
/// The modules of a path's tiles and of a vertex mesh are not checked beside it: a program sees the
/// same names in all three, and
/// can declare none of any (`FragmentProgram::try_new`).
///
/// # Errors
/// [`crate::Error::InvalidFragmentShader`] when `naga` rejects the program.
pub fn validate_program(program: &FragmentProgram) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    validate_host_module(
        &host_module_source(program, ProgramModule::Shape),
        program.label(),
    )?;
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

    let is_the_hosts = |name: &Option<String>| {
        name.as_deref()
            .is_some_and(|name| UNCLIPPED.iter().any(|(known, _)| *known == name))
    };
    if !parsed
        .overrides
        .iter()
        .all(|(_, found)| is_the_hosts(&found.name))
    {
        return Err(reject(
            "pipeline-overridable constants are not permitted in FragmentProgram".to_owned(),
        ));
    }
    let expected_entries = [
        ("vs_mesh", ShaderStage::Vertex),
        ("vs_main", ShaderStage::Vertex),
        ("vs_filter", ShaderStage::Vertex),
        ("fs_filter", ShaderStage::Fragment),
        ("fs_main", ShaderStage::Fragment),
        ("fs_screen", ShaderStage::Fragment),
        ("fs_isolated", ShaderStage::Fragment),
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
                    (AddressSpace::Uniform, 2, 0) => 1u32 << 3,
                    (AddressSpace::Handle, 1, b @ 1..=10) => 1u32 << (3 + b),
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
    // `PipelineVariants::viewport_bind_group_layout`, so fragment entry points (`fs_filter` at 3,
    // `fs_main` at 4, `fs_screen` at 5, `fs_isolated` at 6) must not reference it.
    if let Some(vp) = viewport_handle {
        for idx in [3, 4, 5, 6] {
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
    use flui_painting::paint::{BlendMode, FragmentProgram, TileMode};

    use super::{
        FillOutput, FragmentProgramPipelines, FragmentProgramSlot, ImageShaderFlags,
        MAX_FRAGMENT_PIPELINES, ProgramGeometry, ProgramUse, TiledRead, tile_code,
    };
    use crate::device::pipeline_device::{BuildCount, PipelineSource};
    use crate::pipelines::registered::ProgramTable;

    /// Each bit [`TiledRead::bits`], [`ImageShaderFlags::bits`] and a slot pack is the one their
    /// shader reads under its name, and none is another's.
    #[test]
    fn the_bits_of_an_image_read_are_the_shaders() {
        let paint = crate::shaders::IMAGE_SHADER;
        let host = crate::shaders::FRAGMENT_PROGRAM_PREFIX;
        for (shader, name, value) in [
            (paint, "TILED_NEAREST", TiledRead::NEAREST),
            (paint, "TILED_BICUBIC", TiledRead::BICUBIC),
            (paint, "TILED_STRAIGHT", TiledRead::STRAIGHT),
            (paint, "TILED_LEVELS_SHIFT", TiledRead::MIP_LEVELS_SHIFT),
            (paint, "FLAG_VERTEX_COLORS", ImageShaderFlags::VERTEX_COLORS),
            (paint, "FLAG_RANGED", ImageShaderFlags::RANGED),
            (host, "SLOT_BOUND", FragmentProgramSlot::BOUND),
            (paint, "TILE_DECAL", tile_code(TileMode::Decal)),
        ] {
            assert_eq!(
                crate::shaders::wgsl_u32_const(shader, name),
                value,
                "{name}"
            );
        }
        let read = TiledRead {
            mip_levels: 12,
            nearest: true,
            bicubic: true,
            straight: true,
        };
        let every = ImageShaderFlags {
            read,
            ranged: true,
            vertex_colors: true,
        };
        assert_eq!(every.bits(), 31 | (12 << 16));
        assert_eq!(FragmentProgramSlot::BOUND | read.bits(), 15 | (12 << 16));
        assert_eq!(ImageShaderFlags::default().bits(), 0);
    }

    #[test]
    fn fragment_program_cache_evicts_least_recently_used_and_counts_builds() {
        let device = crate::tests::support::noop_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let set = crate::tests::support::pipeline_set(&device, format);
        let source = PipelineSource::default();
        let builds = BuildCount::default();
        let gpu = source.on_frame(&device, &builds);
        let mut cache = FragmentProgramPipelines::new(
            gpu,
            format,
            set.viewport_bind_group_layout(),
            &ProgramTable::default(),
        );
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
        let mut draw = |program: &FragmentProgram| {
            let _pipeline = cache
                .fragment_program(
                    gpu,
                    program,
                    FillOutput::Folded(BlendMode::SrcOver),
                    ProgramGeometry::Quad,
                    ProgramUse::Paint,
                )
                .unwrap();
            builds.take()
        };

        let (last, kept) = programs.split_last().expect("more than one program");
        assert!(kept.iter().all(|program| draw(program) == 1));
        // The second program is the least recently used once the first is drawn again.
        assert_eq!(draw(&programs[0]), 0);
        assert_eq!(draw(last), 1);
        for program in [&programs[0], &programs[2]] {
            assert_eq!(draw(program), 0, "only the least recently used went");
        }
        assert_eq!(draw(&programs[1]), 1);
        assert_eq!(cache.program_pipelines(), MAX_FRAGMENT_PIPELINES);
    }

    /// A program is validated and compiled once however many pipelines draw it.
    ///
    /// Red-check: make the shader anew for each pipeline in
    /// `FragmentProgramPipelines::fragment_program`.
    /// ```diff
    /// src/pipelines/fragment_program.rs
    /// -                of_program.find(|(held, _)| held.0 == key.0 && held.2.module() == geometry.module())
    /// +                of_program.find(|_| false)
    /// ```
    #[test]
    fn a_program_drawn_under_two_modes_is_compiled_once() {
        let device = crate::tests::support::noop_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let set = crate::tests::support::pipeline_set(&device, format);
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let mut cache = FragmentProgramPipelines::new(
            gpu,
            format,
            set.viewport_bind_group_layout(),
            &ProgramTable::default(),
        );
        let program = FragmentProgram::try_new(
            "two modes",
            "fn flui_fragment(coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return uv.xyxy; }",
            0,
        )
        .expect("the program is valid");
        for mode in [BlendMode::SrcOver, BlendMode::Xor] {
            cache
                .fragment_program(
                    gpu,
                    &program,
                    FillOutput::Folded(mode),
                    ProgramGeometry::Quad,
                    ProgramUse::Paint,
                )
                .expect("the program is drawn");
        }
        assert_eq!(cache.program_pipelines(), 2);
        assert_eq!(source.table().watch.take_compiled().len(), 1);
    }

    /// What is said of the pipeline of a program nobody registered is said once the cache holds
    /// it: a subscriber that panics costs the event alone, not a build in every frame.
    ///
    /// Red-check: call `answered` in `FragmentProgramPipelines::fragment_program`
    /// before the pipeline is inserted.
    /// ```diff
    /// src/pipelines/fragment_program.rs
    /// -            self.fragment_pipelines.insert(
    /// -                key,
    /// -                CachedFragmentPipeline {
    /// -                    pipeline,
    /// -                    shader,
    /// -                    last_used: serial,
    /// -                },
    /// -            );
    /// -            request.answered(Found::Built);
    /// +            request.answered(Found::Built);
    /// +            self.fragment_pipelines.insert(
    /// +                key,
    /// +                CachedFragmentPipeline {
    /// +                    pipeline,
    /// +                    shader,
    /// +                    last_used: serial,
    /// +                },
    /// +            );
    /// ```
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_subscriber_hears_of_a_programs_pipeline_the_cache_has() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        use crate::tests::support::PanickingSubscriber;

        let device = crate::tests::support::noop_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let set = crate::tests::support::pipeline_set(&device, format);
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let mut cache = FragmentProgramPipelines::new(
            gpu,
            format,
            set.viewport_bind_group_layout(),
            &ProgramTable::default(),
        );
        let program = FragmentProgram::try_new(
            "a program heard of",
            "fn flui_fragment(coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return uv.xyxy; }",
            0,
        )
        .expect("the program is valid");
        let heard = tracing::subscriber::with_default(PanickingSubscriber, || {
            catch_unwind(AssertUnwindSafe(|| {
                let _pipeline = cache.fragment_program(
                    gpu,
                    &program,
                    FillOutput::Folded(BlendMode::SrcOver),
                    ProgramGeometry::Quad,
                    ProgramUse::Paint,
                );
            }))
        });
        assert!(heard.is_err(), "the subscriber heard of it");
        assert_eq!(cache.program_pipelines(), 1);
    }

    /// The names the host declares at module scope around a program: each
    /// `fn`, `struct`, `const`, `var`, `alias` and `override` outside a brace.
    fn host_module_scope_names() -> Vec<String> {
        let host = [
            crate::shaders::FRAGMENT_PROGRAM_PREFIX,
            crate::shaders::FRAGMENT_PROGRAM_TILES_PREFIX,
            crate::shaders::FRAGMENT_PROGRAM_VERTICES_PREFIX,
            crate::shaders::FRAGMENT_PROGRAM_SUFFIX,
        ]
        .map(|text| text.to_string())
        .join("\n");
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
                "extra_group2",
                "@group(2) @binding(0) var<uniform> sneak: vec4<f32>;\n\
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
