//! Decoded image filter parameters, shared by recording and both replay paths.

use std::sync::Arc;

use flui_painting::{
    paint::{BlendMode, ColorFilter, ColorMatrix},
    styling::Color,
};
use smallvec::{SmallVec, smallvec};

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
                QUAD_FILTERS_UNIFORM_BYTES,
                limits.max_uniform_buffer_binding_size,
            ),
            (
                "image filter buffer bytes",
                QUAD_FILTERS_UNIFORM_BYTES,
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
        value.kind = MATRIX_KIND;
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

    /// What `filters` do one after another, in as few stages as show the same ([`joined`]).
    fn stages_of(
        filters: impl ExactSizeIterator<Item = LayerFilter>,
        past_one: bool,
    ) -> SmallVec<[Self; 2]> {
        let filters: SmallVec<[LayerFilter; 4]> = match filters.len() {
            0 | 1 => filters.collect(),
            _ => joined(filters, past_one),
        };
        if let [
            LayerFilter::Mode { color, blend_mode },
            LayerFilter::ColorMatrix(matrix),
        ] = filters.as_slice()
        {
            return smallvec![Self::mode_then_matrix(*color, *blend_mode, matrix)];
        }
        let stage = |filter| match filter {
            LayerFilter::Mode { color, blend_mode } => Self::mode(color, blend_mode),
            LayerFilter::ColorMatrix(matrix) => Self::matrix(&matrix),
            LayerFilter::Gamma(direction) => Self::gamma(direction),
        };
        filters.into_iter().map(stage).collect()
    }
}

/// `filters` with each blend that comes to a matrix as that matrix, and with matrices after each other multiplied
/// where nothing is lost between them.
///
/// A stage holds its result to the unit range, so only a matrix that never leaves it joins the next, and the next
/// must leave transparency clear, since a transparent colour is black to it. Where the first may read colours
/// `past_one`, as on a display with headroom, the filters stay as they are through the first matrix or gamma: a
/// matrix that never leaves the unit range from inside it does from outside, and a blend holds the premultiplied
/// colour, not the straight one. What that matrix or gamma makes is in the range, so those after it join.
fn joined(
    filters: impl IntoIterator<Item = LayerFilter>,
    past_one: bool,
) -> SmallVec<[LayerFilter; 4]> {
    let mut joined = SmallVec::<[LayerFilter; 4]>::new();
    // How many at the start stay, while one that reads colours past 1.0 may follow.
    let (mut kept, mut past_one) = (0, past_one);
    for filter in filters {
        if past_one {
            past_one = matches!(filter, LayerFilter::Mode { .. });
            joined.push(filter);
            kept = joined.len();
            continue;
        }
        let filter = match filter {
            LayerFilter::Mode { color, blend_mode } => {
                matrix_of_mode(color, blend_mode).map_or(filter, LayerFilter::ColorMatrix)
            }
            _ => filter,
        };
        if let (Some(LayerFilter::ColorMatrix(first)), LayerFilter::ColorMatrix(second)) =
            (joined.iter_mut().skip(kept).next_back(), &filter)
            && stays_in_range(first)
            && scales_alpha(second)
            && let Ok(product) = second.try_multiply(first)
        {
            *first = product;
        } else {
            joined.push(filter);
        }
    }
    joined
}

/// The matrix that blends the straight `color` over any other by `mode`, of the modes that come to one.
fn matrix_of_mode([red, green, blue, alpha]: [f32; 4], mode: BlendMode) -> Option<ColorMatrix> {
    let holds = |channel: f32| (0.0..=1.0).contains(&channel);
    if ![red, green, blue, alpha].into_iter().all(holds) {
        return None;
    }
    // What each colour channel is multiplied by and what is added to it, and the factor of the alpha.
    let (factors, added, of_alpha) = match mode {
        BlendMode::Modulate => ([red, green, blue], [0.0; 3], alpha),
        BlendMode::DstIn => ([1.0; 3], [0.0; 3], alpha),
        BlendMode::DstOut => ([1.0; 3], [0.0; 3], 1.0 - alpha),
        BlendMode::SrcIn => ([0.0; 3], [red, green, blue], alpha),
        BlendMode::SrcAtop => (
            [1.0 - alpha; 3],
            [red, green, blue].map(|channel| channel * alpha),
            1.0,
        ),
        _ => return None,
    };
    let mut values = [0.0; 20];
    for channel in 0..3 {
        values[channel * 6] = factors[channel];
        values[channel * 5 + 4] = added[channel];
    }
    values[18] = of_alpha;
    Some(ColorMatrix::new(values))
}

/// Whether `matrix` makes no channel of a colour in the unit range leave it, but for a rounding.
fn stays_in_range(matrix: &ColorMatrix) -> bool {
    const ROUNDING: f32 = 1e-5;
    let (rows, _) = matrix.values().as_chunks::<5>();
    rows.iter().all(|[weights @ .., offset]| {
        let least = weights.iter().fold(*offset, |sum, one| sum + one.min(0.0));
        let most = weights.iter().fold(*offset, |sum, one| sum + one.max(0.0));
        least >= -ROUNDING && most <= 1.0 + ROUNDING
    })
}

/// Whether the alpha `matrix` makes is a multiple of the alpha it reads.
fn scales_alpha(matrix: &ColorMatrix) -> bool {
    let values = matrix.values();
    values[15..18] == [0.0; 3] && values[19] == 0.0
}

/// The columns of `matrix` as a shader multiplies by them, and what it adds.
///
/// No sum of a row over a colour overflows `f32`, which WGSL gives no meaning: a row with a number past 2^100, room
/// for the colours of half floats, has its huge numbers, those past 2^64, scaled down to that together. The shader
/// holds what the row makes to the unit range, and one of them alone is out of it either way. The others stay: they
/// show where the huge ones cancel or meet a channel of zero. In such a row one just past 2^64 against another just
/// short of it is not kept in proportion.
pub(crate) fn columns_of(matrix: &ColorMatrix) -> ([[f32; 4]; 4], [f32; 4]) {
    const MOST: f32 = (1_u128 << 100) as f32;
    const HUGE: f32 = (1_u128 << 64) as f32;
    let mut rows = *matrix.values();
    for row in rows.as_chunks_mut::<5>().0 {
        let largest = row.iter().fold(0.0_f32, |most, one| most.max(one.abs()));
        if largest > MOST {
            for number in row.iter_mut().filter(|number| number.abs() > HUGE) {
                *number = *number / largest * MOST;
            }
        }
    }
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
    /// How many stages at the start are matrices, at most [`MOST_LEADING_MATRICES`].
    leading_matrices: u32,
    _pad: [u32; 2],
    stages: [generated::image_source_filter_layout::ImageSourceFilter; MOST_QUAD_FILTERS],
}

/// The kind of a stage that is a matrix, as `image_source_filter.wgsl` numbers it.
const MATRIX_KIND: u32 = 1;

/// The most matrices `image_source_filters.wgsl` runs ahead of its loop.
const MOST_LEADING_MATRICES: usize = 8;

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

    /// How many stages a pixel passes through.
    pub(crate) fn stages(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Chain(stages) => stages.len(),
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
        let matrices = stages.iter().take(MOST_LEADING_MATRICES);
        value.leading_matrices = matrices
            .take_while(|ImageSourceFilter(stage)| stage.kind == MATRIX_KIND)
            .count() as u32;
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
    /// What the quad that shows a layer does to its texels, which may hold colours `past_one`: all of the layer's
    /// `filters`, in their order.
    pub(crate) fn of_layer(filters: &LayerFilterChain, past_one: bool) -> Self {
        let mut filters = filters.as_slice();
        let (mut alpha_only, mut tint) = (false, [1.0; 4]);
        if let [before @ .., LayerFilter::Mode { color, blend_mode }] = filters {
            // What a filter makes is held to 1.0.
            let past_one = past_one && before.is_empty();
            let product = Product::of_destination(*color, *blend_mode, past_one);
            // The alpha is taken before the filters, and the tint after them.
            if let Some(product) = product.filter(|one| before.is_empty() || !one.alpha_only) {
                (alpha_only, tint) = (product.alpha_only, product.factor);
                filters = before;
            }
        }
        Self {
            alpha_only,
            filter: QuadFilter::of(&ImageSourceFilter::stages_of(
                filters.iter().copied(),
                past_one,
            )),
            tint,
        }
    }

    fn through_matrices(matrices: &[ImageFilterPass], past_one: bool) -> Option<Self> {
        let matrices = matrices.iter().map(|pass| match pass {
            ImageFilterPass::ColorMatrix(matrix) => LayerFilter::ColorMatrix(*matrix),
            _ => panic!("BUG: a quad applies matrices of colours, not {pass:?}"),
        });
        let stages = ImageSourceFilter::stages_of(matrices, past_one);
        let filter = Some(QuadFilter::of(&stages)?);
        Some(Self {
            filter,
            ..Self::PLAIN
        })
    }

    /// Takes from the end of `passes`, those of a pane, the matrices of colours its quad applies: the copy of the
    /// backdrop holds every pixel the pane writes, so with no other pass before them they may colour transparency too.
    pub(crate) fn take_matrices_of_a_pane(
        passes: &mut SmallVec<[ImageFilterPass; 1]>,
        past_one: bool,
    ) -> Option<Self> {
        if (passes.iter()).all(|pass| matches!(pass, ImageFilterPass::ColorMatrix(_))) {
            let coloring = Self::through_matrices(passes, past_one);
            passes.clear();
            return coloring;
        }
        Self::take_matrices_of(passes, past_one)
    }

    /// Takes from the end of `passes` the matrices of colours one quad applies to what the passes before them
    /// make, `None` where they end with another. A matrix that colours transparency reads past what they hold, so
    /// it stays a pass, and those before it do.
    pub(crate) fn take_matrices_of<A: smallvec::Array<Item = ImageFilterPass>>(
        passes: &mut SmallVec<A>,
        past_one: bool,
    ) -> Option<Self> {
        let is_the_quads = |pass: &ImageFilterPass| match pass {
            ImageFilterPass::ColorMatrix(matrix) => !matrix.modifies_transparent_black(),
            _ => false,
        };
        let last_pass = passes.iter().rposition(|pass| !is_the_quads(pass))?;
        let coloring = Self::through_matrices(&passes[last_pass + 1..], past_one)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use flui_painting::paint::FilterAmount;

    /// Numbers from 0.0 to 1.0, the same in every run.
    struct Numbers(u64);

    impl Numbers {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            (self.0 >> 40) as f32 / (1_u64 << 24) as f32
        }

        fn color(&mut self) -> [f32; 4] {
            // Clear and full channels among them.
            std::array::from_fn(|_| (self.next() * 1.4 - 0.2).clamp(0.0, 1.0))
        }
    }

    /// `filters` one after another, each held to the unit range and black where it is transparent.
    fn shown(filters: &[LayerFilter], color: [f32; 4]) -> [f32; 4] {
        filters.iter().fold(color, |color, filter| {
            let made = match filter {
                LayerFilter::ColorMatrix(matrix) => matrix.apply(color),
                LayerFilter::Mode {
                    color: of,
                    blend_mode,
                } => {
                    let [of, under] = [*of, color].map(Color::from_rgba_f32_array);
                    of.blend(under, *blend_mode).to_rgba_f32_array()
                }
                LayerFilter::Gamma(_) => panic!("no gamma is asked for here"),
            };
            if made[3] > 0.0 { made } else { [0.0; 4] }
        })
    }

    /// Chains of matrices and blends show the same joined, over colours with clear and full channels, and enough of
    /// them join.
    ///
    /// Red-check: join a matrix that leaves the unit range, join one that colours transparency, or multiply the two
    /// the wrong way round.
    ///
    /// ```diff
    /// src/record/image_source.rs
    /// -            && stays_in_range(first)
    /// ```
    ///
    /// ```diff
    /// src/record/image_source.rs
    /// -            && scales_alpha(second)
    /// ```
    ///
    /// ```diff
    /// src/record/image_source.rs
    /// -            && let Ok(product) = second.try_multiply(first)
    /// +            && let Ok(product) = first.try_multiply(second)
    /// ```
    #[test]
    fn joined_filters_show_what_they_do_apart() {
        let mut numbers = Numbers(7);
        let one = |numbers: &mut Numbers| {
            let amount = numbers.next() * 1.6;
            let filter = match (numbers.next() * 8.0) as u32 {
                0 => ColorMatrix::saturation(FilterAmount::new(amount)),
                1 => ColorMatrix::contrast(FilterAmount::new(amount)),
                2 => ColorMatrix::invert(),
                // Any alpha of the colours, and a floor under the alpha.
                3 => ColorMatrix::new(std::array::from_fn(|_| numbers.next() * 0.3 - 0.05)),
                kind => {
                    return LayerFilter::Mode {
                        color: numbers.color(),
                        blend_mode: [
                            BlendMode::Modulate,
                            BlendMode::DstIn,
                            BlendMode::DstOut,
                            BlendMode::SrcIn,
                            BlendMode::SrcAtop,
                            BlendMode::Screen,
                        ][((kind - 4) as f32 * 1.5 + numbers.next() * 1.5) as usize],
                    };
                }
            };
            LayerFilter::ColorMatrix(filter)
        };
        let (mut asked, mut left) = (0, 0);
        for _ in 0..2000 {
            let filters: Vec<_> = (0..4).map(|_| one(&mut numbers)).collect();
            let fewer = joined(filters.iter().copied(), false);
            asked += filters.len();
            left += fewer.len();
            for _ in 0..8 {
                let color = numbers.color();
                let (apart, one) = (shown(&filters, color), shown(&fewer, color));
                // As a target holds them: a faint pixel shows little of its colour.
                let gap = |at: usize| match at {
                    3 => (apart[3] - one[3]).abs(),
                    _ => (apart[at] * apart[3] - one[at] * one[3]).abs(),
                };
                let gap = (0..4).map(gap).fold(0.0, f32::max);
                assert!(gap < 1e-3, "{filters:?} of {color:?}: {apart:?}, {one:?}");
            }
        }
        assert!(left * 4 < asked * 3, "{left} of {asked} left");
    }

    /// The numbers a shader multiplies by make in `f32` what the matrix makes, however large they are, and no sum
    /// overflows.
    ///
    /// Red-check: scale every number of such a row, or none.
    ///
    /// ```diff
    /// src/record/image_source.rs
    /// -            for number in row.iter_mut().filter(|number| number.abs() > HUGE) {
    /// +            for number in row.iter_mut().filter(|number| number.abs() > HUGE - HUGE) {
    /// ```
    ///
    /// ```diff
    /// src/record/image_source.rs
    /// -        if largest > MOST {
    /// +        if largest > f32::INFINITY {
    /// ```
    #[test]
    fn a_matrix_of_large_numbers_overflows_in_no_sum() {
        let row = |numbers: [f32; 5]| {
            let mut values = [0.0; 20];
            values[..5].copy_from_slice(&numbers);
            values[18] = 1.0;
            ColorMatrix::new(values)
        };
        let most = f32::MAX;
        for numbers in [
            [most, most, most, 0.0, 0.0],
            [most, -most, 0.0, 0.0, 0.5],
            [most, -most, 0.0, 0.0, 100.0],
            [-most, -most, 0.0, 0.0, most],
            [most, 0.0, 0.0, 0.0, -most / 2.0],
            [1e30, 0.0, 0.0, 0.0, -1e29],
            [most, 0.0, 0.0, 1.0, 0.0],
            [1e30, 0.0, 0.0, 0.5, 0.0],
            [2.0, -1.0, 0.0, 0.0, 0.25],
        ] {
            let matrix = row(numbers);
            let (columns, added) = columns_of(&matrix);
            for color in [
                [0.0, 0.5, 0.2, 1.0],
                [0.5, 0.5, 0.2, 1.0],
                [1.0, 0.25, 1.0, 0.5],
            ] {
                let sum = (0..4).fold(0.0, |sum, at| sum + columns[at][0] * color[at]) + added[0];
                assert!(sum.is_finite(), "{numbers:?} of {color:?}");
                let shown = sum.clamp(0.0, 1.0);
                let expected = matrix.apply(color)[0];
                assert!(
                    (shown - expected).abs() < 1e-5,
                    "{numbers:?} of {color:?}: {shown}, {expected}"
                );
            }
        }
    }
}
