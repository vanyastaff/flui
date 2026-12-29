//! Decoded image filter parameters, shared by recording and both replay paths.

use flui_painting::{
    paint::{BlendMode, ColorFilter},
    styling::Color,
};

use crate::{
    device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout},
    resources::uniform_pool::{DynamicUniformBinding, RingBlock, UniformPool},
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
        let limits = device.limits();
        let uniform_bytes =
            size_of::<generated::image_source_filter_layout::ImageSourceFilter>() as u64;
        limits.max_bind_groups >= 4
            && limits.max_uniform_buffers_per_shader_stage >= 3
            && limits.max_uniform_buffer_binding_size >= uniform_bytes
            && limits.max_buffer_size >= uniform_bytes
    }

    fn from_filter(filter: ColorFilter) -> Self {
        let mut value = generated::image_source_filter_layout::ImageSourceFilter::zeroed();
        match filter {
            ColorFilter::Mode { color, blend_mode } => {
                value.color = color.to_rgba_f32_array();
                value.mode = crate::shaders::blend_mode_number(blend_mode);
            }
            ColorFilter::Matrix(matrix) => {
                value.kind = 1;
                Self::set_matrix(&mut value, &matrix);
            }
            ColorFilter::ModeThenMatrix {
                color,
                blend_mode,
                matrix,
            } => {
                value.color = color.to_rgba_f32_array();
                value.mode = crate::shaders::blend_mode_number(blend_mode);
                value.kind = 4;
                Self::set_matrix(&mut value, &matrix);
            }
            ColorFilter::SrgbToLinearGamma => {
                value.kind = 2;
            }
            ColorFilter::LinearToSrgbGamma => {
                value.kind = 2;
                value.mode = 1;
            }
        }
        Self(value)
    }

    /// Writes `matrix` into the uniform's column-major matrix and its offset column.
    fn set_matrix(
        value: &mut generated::image_source_filter_layout::ImageSourceFilter,
        matrix: &flui_painting::paint::ColorMatrix,
    ) {
        let matrix = matrix.values();
        for row in 0..4 {
            for column in 0..4 {
                value.matrix[column][row] = matrix[row * 5 + column];
            }
            value.offset[row] = matrix[row * 5 + 4];
        }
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
        uniforms: &mut UniformPool,
    ) -> crate::error::Result<DynamicUniformBinding> {
        if !Self::can_build_pipelines(device) {
            return Err(crate::Error::PreparedResourceLimit {
                resource: "image filter bind groups",
                requested: 4,
                limit: device.limits().max_bind_groups as usize,
            });
        }
        Ok(uniforms.alloc_block(RingBlock::ImageFilter, bytemuck::bytes_of(&self.0), layout))
    }
}

/// What becomes of an image's sampled colour before it is laid over the target: its filter and
/// the colour of its paint.
///
/// A filter that comes to a product with one colour is that colour in the draw's own data, so the
/// draw binds no filter and joins its neighbours' (ADR-0501 §4). The rest is [`Self::filter`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ImageColoring {
    /// Whether the sample gives its alpha alone, in all four channels.
    pub(crate) alpha_only: bool,
    /// The filter the sample, or its alpha, passes through before the product.
    pub(crate) filter: Option<ImageSourceFilter>,
    /// The premultiplied colour it is multiplied by.
    pub(crate) tint: [f32; 4],
}

impl ImageColoring {
    /// An image under a paint of `color`, with no filter.
    pub(crate) fn painted(color: Color) -> Self {
        Self {
            alpha_only: false,
            filter: None,
            tint: premultiplied(color),
        }
    }

    /// An image through `filter` under a paint of `color`. The sample may pass 1.0 where the
    /// image is `ranged`.
    pub(crate) fn filtered(filter: ColorFilter, color: Color, ranged: bool) -> Self {
        let painted = Self::painted(color);
        let product = match filter {
            ColorFilter::Mode { color, blend_mode } => {
                Product::of_destination(color, blend_mode, ranged)
            }
            _ => None,
        };
        painted.through(product, || ImageSourceFilter::from_filter(filter))
    }

    /// An image as the source over a sprite's own `sprite` colour, combined by `mode`, under a
    /// paint of `color`, as `Canvas::draw_atlas` combines them.
    pub(crate) fn sprite(sprite: Color, mode: BlendMode, color: Color, ranged: bool) -> Self {
        let painted = Self::painted(color);
        // The image alone, whatever the sprite's colour.
        if mode == BlendMode::Src {
            return painted;
        }
        let product = if mode == BlendMode::Modulate {
            // Held to no range, as a vertex colour is.
            Some(Product {
                alpha_only: false,
                factor: premultiplied(sprite),
            })
        } else {
            operands_swapped(mode).and_then(|mode| Product::of_destination(sprite, mode, ranged))
        };
        painted.through(product, || ImageSourceFilter::sprite_blend(sprite, mode))
    }

    fn through(self, product: Option<Product>, filter: impl FnOnce() -> ImageSourceFilter) -> Self {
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

/// A blend of one colour with an image that comes to the image, or its alpha alone, times
/// `factor`.
struct Product {
    alpha_only: bool,
    factor: [f32; 4],
}

impl Product {
    /// The product `color` laid over an image by `mode` comes to, `None` where it comes to none.
    /// A blend is held to 0.0 to 1.0 and a product is not, so neither a colour past that nor the
    /// colour of a `ranged` image is multiplied.
    fn of_destination(color: Color, mode: BlendMode, ranged: bool) -> Option<Self> {
        let source = premultiplied(color);
        if !color
            .to_rgba_f32_array()
            .iter()
            .all(|channel| (0.0..=1.0).contains(channel))
        {
            return None;
        }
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
        (alpha_only || !ranged).then_some(Self { alpha_only, factor })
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

fn premultiplied(color: Color) -> [f32; 4] {
    let [red, green, blue, alpha] = color.to_rgba_f32_array();
    [red * alpha, green * alpha, blue * alpha, alpha]
}

use bytemuck::Zeroable;

/// The bytes of a filter.
pub(crate) const IMAGE_FILTER_UNIFORM_BYTES: u64 =
    size_of::<generated::image_source_filter_layout::ImageSourceFilter>() as u64;

/// The group an image's colour filter is bound at.
pub(crate) fn layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "Image Source Filter Layout",
        &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: std::num::NonZeroU64::new(IMAGE_FILTER_UNIFORM_BYTES),
            },
            count: None,
        }],
    )
}
