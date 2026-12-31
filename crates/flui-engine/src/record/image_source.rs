//! Decoded image filter parameters, shared by recording and both replay paths.

use std::sync::Arc;

use flui_painting::{
    paint::{BlendMode, ColorFilter, ColorMatrix},
    styling::Color,
};
use smallvec::SmallVec;

use crate::{
    device::domain::PreparedCost,
    device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout},
    record::command_ir::{GammaDirection, ImageFilterPass, LayerFilter, LayerFilterChain},
    resources::GpuResources,
    resources::uniform_pool::{
        DynamicUniformBinding, IMAGE_FILTER_UNIFORM_BYTES, QUAD_FILTERS_UNIFORM_BYTES, RingBlock,
    },
};

/// A uniform is also the batch identity: two draws only share a batch when all
/// effective filter parameters agree. Images keep their original texture key.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ImageSourceFilter(generated::image_source_filter_layout::ImageSourceFilter);

// The generated module owns the WGSL layout and checks every uniform offset.
#[allow(
    missing_docs,
    missing_debug_implementations,
    unsafe_code,
    unused,
    dead_code,
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    elided_lifetimes_in_paths,
    unused_doc_comments,
    unreachable_pub,
    clippy::all,
    clippy::pedantic,
    reason = "wgsl_bindgen output: which of these lints fire depends on the shader's bindings and the generator version, and the file is regenerated into OUT_DIR on every build"
)]
#[expect(
    clippy::allow_attributes_without_reason,
    reason = "wgsl_bindgen writes its own bare `#[allow]` attributes into OUT_DIR, which this crate cannot annotate"
)]
#[expect(
    clippy::undocumented_unsafe_blocks,
    reason = "wgsl_bindgen writes `unsafe impl bytemuck::Pod`/`Zeroable` for each uniform struct into OUT_DIR, where no SAFETY comment can live; its generated const asserts pin every field offset, the alignment and the size to the WGSL layout"
)]
mod generated {
    include!(concat!(
        env!("OUT_DIR"),
        "/image_source_filter_generated.rs"
    ));
}

impl ImageSourceFilter {
    pub(crate) fn can_build_pipelines(device: &wgpu::Device) -> bool {
        Self::needs(device)
            .iter()
            .all(|(_, requested, limit)| requested <= limit)
    }

    /// What the pipelines of a filter ask of `device`: the resource, how much, and its limit.
    fn needs(device: &wgpu::Device) -> [(&'static str, u64, u64); 4] {
        let limits = device.limits();
        [
            (
                "image filter bind groups",
                4,
                u64::from(limits.max_bind_groups),
            ),
            (
                "image filter uniform buffers",
                3,
                u64::from(limits.max_uniform_buffers_per_shader_stage),
            ),
            (
                "image filter uniform bytes",
                IMAGE_FILTER_UNIFORM_BYTES,
                limits.max_uniform_buffer_binding_size,
            ),
            (
                "image filter buffer bytes",
                IMAGE_FILTER_UNIFORM_BYTES,
                limits.max_buffer_size,
            ),
        ]
    }

    fn from_filter(filter: ColorFilter) -> Self {
        match filter {
            ColorFilter::Mode { color, blend_mode } => {
                Self::mode(color.to_rgba_f32_array(), blend_mode)
            }
            ColorFilter::Matrix(matrix) => Self::matrix(&matrix),
            ColorFilter::ModeThenMatrix {
                color,
                blend_mode,
                matrix,
            } => Self::mode_then_matrix(color.to_rgba_f32_array(), blend_mode, &matrix),
            ColorFilter::SrgbToLinearGamma => Self::gamma(GammaDirection::SrgbToLinear),
            ColorFilter::LinearToSrgbGamma => Self::gamma(GammaDirection::LinearToSrgb),
        }
    }

    /// The straight `color` over the image by `mode`.
    fn mode(color: [f32; 4], mode: BlendMode) -> Self {
        let mut value = generated::image_source_filter_layout::ImageSourceFilter::zeroed();
        value.color = color;
        value.mode = crate::shaders::blend_mode_number(mode);
        Self(value)
    }

    fn matrix(matrix: &ColorMatrix) -> Self {
        let mut value = generated::image_source_filter_layout::ImageSourceFilter::zeroed();
        value.kind = 1;
        Self::set_matrix(&mut value, matrix);
        Self(value)
    }

    fn mode_then_matrix(color: [f32; 4], mode: BlendMode, matrix: &ColorMatrix) -> Self {
        let Self(mut value) = Self::mode(color, mode);
        value.kind = 4;
        Self::set_matrix(&mut value, matrix);
        Self(value)
    }

    fn gamma(direction: GammaDirection) -> Self {
        let mut value = generated::image_source_filter_layout::ImageSourceFilter::zeroed();
        value.kind = 2;
        value.mode = match direction {
            GammaDirection::SrgbToLinear => 0,
            GammaDirection::LinearToSrgb => 1,
        };
        Self(value)
    }

    /// Writes `matrix` into the uniform's column-major matrix and its offset column.
    fn set_matrix(
        value: &mut generated::image_source_filter_layout::ImageSourceFilter,
        matrix: &ColorMatrix,
    ) {
        (value.matrix, value.offset) = columns_of(matrix);
    }

    /// Combines an interpolated premultiplied image sample (the source) with
    /// `color` (the destination) by `blend_mode`, as `Canvas::draw_atlas`
    /// combines each sprite's colour with its image.
    fn sprite_blend(color: Color, blend_mode: BlendMode) -> Self {
        let mut value = generated::image_source_filter_layout::ImageSourceFilter::zeroed();
        value.color = color.to_rgba_f32_array();
        value.kind = 3;
        value.mode = crate::shaders::blend_mode_number(blend_mode);
        Self(value)
    }

    /// Uploads the filter for a draw that binds it at group 3.
    pub(crate) fn upload(
        self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
    ) -> crate::error::Result<DynamicUniformBinding> {
        Self::admit(device, resources)?;
        Ok(resources.uniform_pool_mut().alloc_block(
            RingBlock::ImageFilter,
            bytemuck::bytes_of(&self.0),
            layout,
        ))
    }

    /// Charges the upload of a filter, and refuses a `device` that cannot build the pipelines of one.
    fn admit(device: &wgpu::Device, resources: &mut GpuResources) -> crate::error::Result<()> {
        for (resource, requested, limit) in Self::needs(device) {
            if requested > limit {
                return Err(crate::Error::PreparedResourceLimit {
                    resource,
                    requested: requested as usize,
                    limit: limit as usize,
                });
            }
        }
        resources.reserve_prepared(PreparedCost::objects(1))?;
        Ok(())
    }

    /// What `filters` do one after another: a blend and the matrix after it are one stage.
    fn stages_of(mut filters: &[LayerFilter]) -> SmallVec<[Self; 2]> {
        let mut stages = SmallVec::new();
        while let [first, rest @ ..] = filters {
            filters = rest;
            stages.push(match (*first, rest) {
                (
                    LayerFilter::Mode { color, blend_mode },
                    [LayerFilter::ColorMatrix(matrix), after @ ..],
                ) => {
                    filters = after;
                    Self::mode_then_matrix(color, blend_mode, matrix)
                }
                (LayerFilter::Mode { color, blend_mode }, _) => Self::mode(color, blend_mode),
                (LayerFilter::ColorMatrix(matrix), _) => Self::matrix(&matrix),
                (LayerFilter::Gamma(direction), _) => Self::gamma(direction),
            });
        }
        stages
    }
}

/// The columns of `matrix` as a shader multiplies by them, and what it adds.
pub(crate) fn columns_of(matrix: &ColorMatrix) -> ([[f32; 4]; 4], [f32; 4]) {
    let rows = matrix.values();
    let column = |column: usize| std::array::from_fn(|row| rows[row * 5 + column]);
    (std::array::from_fn(column), column(4))
}

/// The most filters one quad applies, which `image_source_filters.wgsl` has room for.
pub(crate) const MOST_QUAD_FILTERS: usize = 16;

const _: () = assert!(super::filter_chain::MAX_STEPS <= MOST_QUAD_FILTERS);

/// What the texels of a layer, of a filter's picture or of a backdrop pass through in the quad that shows them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum QuadFilter {
    One(ImageSourceFilter),
    /// Several, in their order: at most [`MOST_QUAD_FILTERS`].
    Chain(Arc<[ImageSourceFilter]>),
}

/// Matches `ImageSourceFilters` in `shaders/image_source_filters.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FilterStages {
    count: u32,
    _pad: [u32; 3],
    stages: [generated::image_source_filter_layout::ImageSourceFilter; MOST_QUAD_FILTERS],
}

const _: () = {
    assert!(size_of::<FilterStages>() as u64 == QUAD_FILTERS_UNIFORM_BYTES);
    assert!(std::mem::offset_of!(FilterStages, stages) == 16);
};

impl QuadFilter {
    /// `None` of no stage.
    fn of(stages: &[ImageSourceFilter]) -> Option<Self> {
        debug_assert!(
            stages.len() <= MOST_QUAD_FILTERS,
            "BUG: {} colour filters in one quad",
            stages.len()
        );
        match stages {
            [] => None,
            [only] => Some(Self::One(*only)),
            _ => Some(Self::Chain(stages.into())),
        }
    }

    /// Uploads the filter for a draw that binds it at group 3, by the layout of its kind among `one` and `chain`.
    pub(crate) fn upload(
        &self,
        device: &wgpu::Device,
        [one, chain]: [&wgpu::BindGroupLayout; 2],
        resources: &mut GpuResources,
    ) -> crate::error::Result<DynamicUniformBinding> {
        let stages = match self {
            Self::One(filter) => return filter.upload(device, one, resources),
            Self::Chain(stages) => stages,
        };
        ImageSourceFilter::admit(device, resources)?;
        let mut value = FilterStages::zeroed();
        value.count = stages.len() as u32;
        for (place, ImageSourceFilter(stage)) in value.stages.iter_mut().zip(stages.iter()) {
            *place = *stage;
        }
        // The shader reads `count` stages and no more.
        let written = std::mem::offset_of!(FilterStages, stages) + size_of_val(&**stages);
        Ok(resources.uniform_pool_mut().alloc_block(
            RingBlock::QuadFilters,
            &bytemuck::bytes_of(&value)[..written],
            chain,
        ))
    }
}

/// What becomes of an image's sampled colour before it is laid over the target: its filter and
/// the colour of its paint.
///
/// A filter that comes to a product with one colour is that colour in the draw's own data, so the
/// draw binds no filter and joins its neighbours' (ADR-0501 §4). The rest is [`Self::filter`]: one of a
/// decoded image, and of a texture made in the frame a [`QuadFilter`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ImageColoring<F = ImageSourceFilter> {
    /// Whether the sample gives its alpha alone, in all four channels.
    pub(crate) alpha_only: bool,
    /// The filter the sample, or its alpha, passes through before the product.
    pub(crate) filter: Option<F>,
    /// The premultiplied colour it is multiplied by.
    pub(crate) tint: [f32; 4],
}

impl ImageColoring {
    /// An image under a paint of `color`, with no filter.
    pub(crate) fn painted(color: Color) -> Self {
        Self {
            alpha_only: false,
            filter: None,
            tint: premultiplied(color.to_rgba_f32_array()),
        }
    }

    /// An image through `filter` under a paint of `color`. The sample may pass 1.0 where the
    /// image is `past_one`, one whose texels hold it to no range.
    pub(crate) fn filtered(filter: ColorFilter, color: Color, past_one: bool) -> Self {
        let painted = Self::painted(color);
        let product = match filter {
            ColorFilter::Mode { color, blend_mode } => {
                Product::of_destination(color.to_rgba_f32_array(), blend_mode, past_one)
            }
            _ => None,
        };
        painted.through(product, || ImageSourceFilter::from_filter(filter))
    }

    /// An image as the source over a sprite's own `sprite` colour, combined by `mode`, under a
    /// paint of `color`, as `Canvas::draw_atlas` combines them.
    pub(crate) fn sprite(sprite: Color, mode: BlendMode, color: Color, past_one: bool) -> Self {
        let painted = Self::painted(color);
        // The image alone, whatever the sprite's colour.
        if mode == BlendMode::Src {
            return painted;
        }
        let product = if mode == BlendMode::Modulate {
            // Held to no range, as a vertex colour is.
            Some(Product {
                alpha_only: false,
                factor: premultiplied(sprite.to_rgba_f32_array()),
            })
        } else {
            operands_swapped(mode).and_then(|mode| {
                Product::of_destination(sprite.to_rgba_f32_array(), mode, past_one)
            })
        };
        painted.through(product, || ImageSourceFilter::sprite_blend(sprite, mode))
    }
}

impl<F> ImageColoring<F> {
    /// A quad that shows its texture times the premultiplied `tint`.
    pub(crate) fn tinted(tint: [f32; 4]) -> Self {
        Self {
            tint,
            ..Self::PLAIN
        }
    }

    /// A quad that shows its texture as it is.
    pub(crate) const PLAIN: Self = Self {
        alpha_only: false,
        filter: None,
        tint: [1.0; 4],
    };

    /// This at `opacity`.
    pub(crate) fn faded(self, opacity: f32) -> Self {
        Self {
            tint: self.tint.map(|channel| channel * opacity.clamp(0.0, 1.0)),
            ..self
        }
    }

    fn through(self, product: Option<Product>, filter: impl FnOnce() -> F) -> Self {
        match product {
            Some(Product { alpha_only, factor }) => Self {
                alpha_only,
                filter: None,
                tint: std::array::from_fn(|channel| factor[channel] * self.tint[channel]),
            },
            None => Self {
                filter: Some(filter()),
                ..self
            },
        }
    }
}

impl ImageColoring<QuadFilter> {
    /// What the quad that shows a layer does to its texels: all of the layer's `filters`, in their order.
    pub(crate) fn of_layer(filters: &LayerFilterChain) -> Self {
        let mut filters = filters.as_slice();
        let (mut alpha_only, mut tint) = (false, [1.0; 4]);
        if let [before @ .., LayerFilter::Mode { color, blend_mode }] = filters {
            // A layer of a window with headroom holds colours past 1.0, and what a filter makes does not.
            let product = Product::of_destination(*color, *blend_mode, before.is_empty());
            // The alpha is taken before the filters, and the tint after them.
            if let Some(product) = product.filter(|one| before.is_empty() || !one.alpha_only) {
                (alpha_only, tint) = (product.alpha_only, product.factor);
                filters = before;
            }
        }
        Self {
            alpha_only,
            filter: QuadFilter::of(&ImageSourceFilter::stages_of(filters)),
            tint,
        }
    }

    fn through_matrices(matrices: &[ImageFilterPass]) -> Option<Self> {
        let stages = matrices.iter().map(|pass| match pass {
            ImageFilterPass::ColorMatrix(matrix) => ImageSourceFilter::matrix(matrix),
            _ => panic!("BUG: a quad applies matrices of colours, not {pass:?}"),
        });
        let filter = Some(QuadFilter::of(&stages.collect::<SmallVec<[_; 2]>>())?);
        Some(Self {
            filter,
            ..Self::PLAIN
        })
    }

    /// Takes from the end of `passes`, those of a pane, the matrices of colours its quad applies: the copy of the
    /// backdrop holds every pixel the pane writes, so with no other pass before them they may colour transparency too.
    pub(crate) fn take_matrices_of_a_pane(
        passes: &mut SmallVec<[ImageFilterPass; 1]>,
    ) -> Option<Self> {
        if (passes.iter()).all(|pass| matches!(pass, ImageFilterPass::ColorMatrix(_))) {
            let coloring = Self::through_matrices(passes);
            passes.clear();
            return coloring;
        }
        Self::take_matrices_of(passes)
    }

    /// Takes from the end of `passes` the matrices of colours one quad applies to what the passes before them
    /// make, `None` where they end with another. A matrix that colours transparency reads past what they hold, so
    /// it stays a pass, and those before it do.
    pub(crate) fn take_matrices_of<A: smallvec::Array<Item = ImageFilterPass>>(
        passes: &mut SmallVec<A>,
    ) -> Option<Self> {
        let is_the_quads = |pass: &ImageFilterPass| match pass {
            ImageFilterPass::ColorMatrix(matrix) => !matrix.modifies_transparent_black(),
            _ => false,
        };
        let last_pass = passes.iter().rposition(|pass| !is_the_quads(pass))?;
        let coloring = Self::through_matrices(&passes[last_pass + 1..])?;
        passes.truncate(last_pass + 1);
        Some(coloring)
    }
}

/// A blend of one colour with an image that comes to the image, or its alpha alone, times
/// `factor`.
#[derive(Clone, Copy)]
struct Product {
    alpha_only: bool,
    factor: [f32; 4],
}

impl Product {
    /// The product `color` laid over an image by `mode` comes to, `None` where it comes to none.
    /// A blend is held to 0.0 to 1.0 and a product is not, so neither a colour past that nor the
    /// colours of an image whose samples may pass 1.0 are multiplied.
    fn of_destination(color: [f32; 4], mode: BlendMode, past_one: bool) -> Option<Self> {
        if !color.iter().all(|channel| (0.0..=1.0).contains(channel)) {
            return None;
        }
        let source = premultiplied(color);
        let alpha = source[3];
        let (alpha_only, factor) = match mode {
            BlendMode::SrcIn => (true, source),
            // Of an opaque colour none of the image shows but its alpha.
            BlendMode::SrcAtop if alpha == 1.0 => (true, source),
            BlendMode::Modulate => (false, source),
            BlendMode::DstIn => (false, [alpha; 4]),
            BlendMode::DstOut => (false, [1.0 - alpha; 4]),
            _ => return None,
        };
        (alpha_only || !past_one).then_some(Self { alpha_only, factor })
    }
}

/// The mode that blends two colours as `mode` does with the first taken for the second, of the
/// modes [`Product::of_destination`] knows whose operands do not trade places freely.
const fn operands_swapped(mode: BlendMode) -> Option<BlendMode> {
    match mode {
        BlendMode::SrcIn => Some(BlendMode::DstIn),
        BlendMode::DstIn => Some(BlendMode::SrcIn),
        BlendMode::SrcOut => Some(BlendMode::DstOut),
        BlendMode::DstAtop => Some(BlendMode::SrcAtop),
        _ => None,
    }
}

fn premultiplied([red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
    [red * alpha, green * alpha, blue * alpha, alpha]
}

use bytemuck::Zeroable;

const _: () = assert!(
    size_of::<generated::image_source_filter_layout::ImageSourceFilter>() as u64
        == IMAGE_FILTER_UNIFORM_BYTES
);

/// The group an image's colour filter is bound at.
pub(crate) fn layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    layout_of(
        gpu,
        "Image Source Filter Layout",
        IMAGE_FILTER_UNIFORM_BYTES,
    )
}

/// The group a quad's chain of colour filters is bound at.
pub(crate) fn chain_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    layout_of(gpu, "Quad Filters Layout", QUAD_FILTERS_UNIFORM_BYTES)
}

fn layout_of(gpu: PipelineDevice<'_>, label: &'static str, bytes: u64) -> GroupLayout {
    gpu.bind_group_layout(
        label,
        &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: std::num::NonZeroU64::new(bytes),
            },
            count: None,
        }],
    )
}
