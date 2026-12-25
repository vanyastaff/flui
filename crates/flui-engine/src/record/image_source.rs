//! Decoded image filter parameters, shared by recording and both replay paths.

use flui_painting::paint::ColorFilter;

use crate::device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout};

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

    pub(crate) fn from_filter(filter: ColorFilter) -> Self {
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
    pub(crate) fn sprite_blend(
        color: flui_painting::styling::Color,
        blend_mode: flui_painting::paint::BlendMode,
    ) -> Self {
        let mut value = generated::image_source_filter_layout::ImageSourceFilter::zeroed();
        value.color = color.to_rgba_f32_array();
        value.kind = 3;
        value.mode = crate::shaders::blend_mode_number(blend_mode);
        Self(value)
    }

    pub(crate) fn prepare_bind_group(
        self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: &mut crate::resources::GpuResources,
    ) -> crate::error::Result<wgpu::BindGroup> {
        let limits = device.limits();
        let uniform_bytes =
            size_of::<generated::image_source_filter_layout::ImageSourceFilter>() as u64;
        for (resource, requested, limit) in [
            (
                "image filter bind groups",
                4,
                u64::from(limits.max_bind_groups),
            ),
            (
                "image filter uniform bytes",
                uniform_bytes,
                limits.max_uniform_buffer_binding_size,
            ),
            (
                "image filter buffer bytes",
                uniform_bytes,
                limits.max_buffer_size,
            ),
        ] {
            if requested > limit {
                return Err(crate::Error::PreparedResourceLimit {
                    resource,
                    requested: requested as usize,
                    limit: limit as usize,
                });
            }
        }
        let bytes = bytemuck::bytes_of(&self.0);
        resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
        let slice = resources.uniform_pool_mut().alloc(bytes);
        resources.count_bind_group_creation();
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Decoded image source filter"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: slice.as_binding_resource(),
            }],
        }))
    }
}

use bytemuck::Zeroable;

/// The group an image's colour filter is bound at.
pub(crate) fn layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "Image Source Filter Layout",
        generated::image_source_filter_layout::WgpuBindGroup0::LAYOUT_DESCRIPTOR.entries,
    )
}
