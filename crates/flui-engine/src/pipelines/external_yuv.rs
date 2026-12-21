//! The pipeline that draws a two-plane Y'CbCr external texture, sampling its
//! planes in place and converting to R'G'B' in the fragment (ADR-0444).

use flui_layer::{YuvColor, YuvPrimaries, YuvTransfer};

use super::{
    PipelineDevice,
    textures::{TextureSourceAlpha, create_instanced_texture_pipeline_from_module},
    variants::{PassDepth, Samples, StrokeDepth},
};

/// The byte size of the conversion uniform: three Y'CbCr rows, three linear
/// primaries rows, and one `[luminance_r, luminance_g, luminance_b, mode]` row.
const CONVERSION_BYTES: u64 = 112;

/// One format's Y'CbCr pipeline and the layout of the bind group a draw binds
/// at group 1: the sampler, the luma plane, the chroma plane and the
/// conversion rows.
#[derive(Clone)]
pub(crate) struct ExternalYuvPipeline {
    pipeline: wgpu::RenderPipeline,
    planes_layout: wgpu::BindGroupLayout,
}

impl ExternalYuvPipeline {
    /// The pipeline drawing into `surface_format` in a pass at `samples`,
    /// between `viewport_layout`
    /// at group 0 and `clip_table_layout` at group 2, as the instanced
    /// texture pipeline sits.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport_layout: &wgpu::BindGroupLayout,
        clip_table_layout: &wgpu::BindGroupLayout,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> Self {
        let device = gpu.device();
        let plane = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let planes_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("External YUV Planes Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                plane(1),
                plane(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(CONVERSION_BYTES),
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("External YUV Pipeline Layout"),
            bind_group_layouts: &[
                Some(viewport_layout),
                Some(&planes_layout),
                Some(clip_table_layout),
            ],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("External YUV Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::TEXTURE_YUV.into()),
        });
        let pipeline = create_instanced_texture_pipeline_from_module(
            gpu,
            surface_format,
            &layout,
            &shader,
            "External YUV Pipeline",
            TextureSourceAlpha::Straight,
            samples,
            PassDepth::passthrough(stroke_depth),
        );
        Self {
            pipeline,
            planes_layout,
        }
    }

    pub(crate) fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipeline
    }

    pub(crate) fn planes_layout(&self) -> &wgpu::BindGroupLayout {
        &self.planes_layout
    }
}

/// Cache key for a Y'CbCr conversion uniform buffer: matrix, range and bit depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct YuvConversionKey {
    pub(crate) color: YuvColor,
    /// `true` for 10-bit P010 stored in the high bits of 16-bit unorm planes;
    /// `false` for 8-bit NV12.
    pub(crate) p010: bool,
}

/// The conversion parameters of `key` in a uniform buffer, filled where it is
/// created, so a draw writes nothing to the queue for them.
pub(crate) fn conversion_buffer(device: &wgpu::Device, key: YuvConversionKey) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("External YUV Conversion"),
        size: CONVERSION_BYTES,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: true,
    });
    let yuv_rows: [[f32; 4]; 3] = if key.p010 {
        key.color.rgb_rows_p010()
    } else {
        key.color.rgb_rows()
    };
    let primaries_rows = key.color.primaries_to_srgb_rows();
    let lum = key.color.primaries.luminance();
    let mode = match (key.color.primaries, key.color.transfer) {
        (YuvPrimaries::Bt709, YuvTransfer::Sdr) => 0.0,
        (_, YuvTransfer::Pq) => 2.0,
        (_, YuvTransfer::Hlg) => 3.0,
        _ => 1.0,
    };
    let block: [[f32; 4]; 7] = [
        yuv_rows[0],
        yuv_rows[1],
        yuv_rows[2],
        primaries_rows[0],
        primaries_rows[1],
        primaries_rows[2],
        [lum[0], lum[1], lum[2], mode],
    ];
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .expect("BUG: a buffer created mapped is mapped over its whole size")
        .copy_from_slice(bytemuck::cast_slice(&block));
    buffer.unmap();
    buffer
}
