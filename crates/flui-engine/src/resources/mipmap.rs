//! GPU box-filter mipmap pyramid generator.
//!
//! One fullscreen downsample pipeline per image texture format, cloned into the
//! painter's [`TextureCache`](super::texture_cache::TextureCache). It generates mip
//! levels `1..mip_level_count` on the GPU by averaging `2x2` taps in premultiplied
//! space and writing straight-alpha texels. Both pipelines are created through the
//! context's `PipelineCache` (ADR-0456 §5): `Rgba8Unorm` eagerly with
//! `PipelineLibrary`, and `Rgba16Float` (for images wider than sRGB, ADR-0470 §3)
//! during deferred warm-up when the adapter renders and filters `Rgba16Float`, or
//! lazily on-frame (counted in `pipeline_builds`) if drawn before warm-up reaches it.

use std::{
    cell::Cell,
    sync::{Arc, OnceLock},
};

use super::texture_cache::{IMAGE_TEXTURE_FORMAT, WIDE_IMAGE_TEXTURE_FORMAT};
use crate::device::pipeline_device::{PipelineDevice, PipelineSource};

/// Whether `adapter` can render mip levels of [`WIDE_IMAGE_TEXTURE_FORMAT`] and
/// sample them through a filtering hardware sampler.
pub(crate) fn can_mipmap_wide_images(adapter: &wgpu::Adapter) -> bool {
    let features = adapter.get_texture_format_features(WIDE_IMAGE_TEXTURE_FORMAT);
    features
        .allowed_usages
        .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
        && features
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE)
}

pub(crate) struct GpuMipmapGenerator {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    /// The downsample pipeline of [`IMAGE_TEXTURE_FORMAT`].
    narrow: wgpu::RenderPipeline,
    /// The downsample pipeline of [`WIDE_IMAGE_TEXTURE_FORMAT`], shared by every clone
    /// and built by deferred warm-up or by the first wide image with a mip chain.
    wide: Arc<OnceLock<wgpu::RenderPipeline>>,
    source: PipelineSource,
    mid_frame_builds: Cell<u32>,
    /// The downsample pipeline of `R8Unorm`, built by the first single-channel gain map
    /// drawn with a mip chain.
    single: Arc<OnceLock<wgpu::RenderPipeline>>,
}

impl Clone for GpuMipmapGenerator {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout.clone(),
            pipeline_layout: self.pipeline_layout.clone(),
            narrow: self.narrow.clone(),
            wide: Arc::clone(&self.wide),
            source: self.source.clone(),
            mid_frame_builds: Cell::new(0),
            single: Arc::clone(&self.single),
        }
    }
}

impl GpuMipmapGenerator {
    /// The pipelines a generator builds with its library: the `Rgba8Unorm` one.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const PIPELINES: u32 = 1;

    /// A generator with this one's `Rgba8Unorm` pipeline that builds the others itself, through
    /// `source`: a clone shares them.
    #[cfg(test)]
    pub(crate) fn copied_through(&self, source: &PipelineSource) -> Self {
        Self {
            wide: Arc::new(OnceLock::new()),
            single: Arc::new(OnceLock::new()),
            source: source.clone(),
            ..self.clone()
        }
    }

    pub(crate) fn new(gpu: PipelineDevice<'_>) -> Self {
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FLUI Mipmap BindGroupLayout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FLUI Mipmap PipelineLayout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let narrow = Self::pipeline(gpu, &pipeline_layout, IMAGE_TEXTURE_FORMAT);
        Self {
            layout,
            pipeline_layout,
            narrow,
            wide: Arc::new(OnceLock::new()),
            source: gpu.owned_source(),
            mid_frame_builds: Cell::new(0),
            single: Arc::new(OnceLock::new()),
        }
    }

    /// The downsample pipeline drawing into `format`.
    fn pipeline(
        gpu: PipelineDevice<'_>,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        let shader = gpu.shader_module(
            "FLUI Mipmap Downsample Shader",
            crate::shaders::MIPMAP_DOWNSAMPLE,
        );
        gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FLUI Mipmap Downsample Pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Whether the `Rgba16Float` pipeline has been built.
    pub(crate) fn has_wide_pipeline(&self) -> bool {
        self.wide.get().is_some()
    }

    /// Builds the [`WIDE_IMAGE_TEXTURE_FORMAT`] downsample pipeline ahead of
    /// the frames through the context's pipeline cache unless already built,
    /// answering whether this call created it.
    pub(crate) fn warm_wide(&self, device: &wgpu::Device) -> bool {
        if self.wide.get().is_some() {
            return false;
        }
        let mut built = false;
        let _ = self.wide.get_or_init(|| {
            built = true;
            Self::pipeline(
                self.source.ahead(device),
                &self.pipeline_layout,
                WIDE_IMAGE_TEXTURE_FORMAT,
            )
        });
        built
    }

    /// Drains on-frame pipeline builds incurred by lazy [`Self::encode`] calls.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.mid_frame_builds.replace(0)
    }

    /// Encodes mip levels `1..mip_level_count` for `texture` onto the frame's
    /// active [`crate::device::encoder::FrameEncoder`] without an extra queue submission.
    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut crate::device::encoder::FrameEncoder,
        texture: &wgpu::Texture,
        mip_level_count: u32,
    ) {
        if mip_level_count <= 1 {
            return;
        }
        let pipeline = match texture.format() {
            IMAGE_TEXTURE_FORMAT => &self.narrow,
            WIDE_IMAGE_TEXTURE_FORMAT => self.wide.get_or_init(|| {
                Self::pipeline(
                    self.source.on_frame(device, &self.mid_frame_builds),
                    &self.pipeline_layout,
                    WIDE_IMAGE_TEXTURE_FORMAT,
                )
            }),
            wgpu::TextureFormat::R8Unorm => self.single.get_or_init(|| {
                Self::pipeline(
                    self.source.ahead(device),
                    &self.pipeline_layout,
                    wgpu::TextureFormat::R8Unorm,
                )
            }),
            _ => {
                debug_assert!(
                    false,
                    "BUG: the image cache uploads only the image texture formats"
                );
                return;
            }
        };
        let views: Vec<wgpu::TextureView> = (0..mip_level_count)
            .map(|mip| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("FLUI Mip Level View"),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();

        for dst_mip in 1..(mip_level_count as usize) {
            encoder.count_bind_group_creations(1);
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Mipmap Level BindGroup"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&views[dst_mip - 1]),
                }],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Mipmap Downsample Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &views[dst_mip],
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::{device::encoder::FrameEncoder, tests::support::noop_device_and_queue};

    /// A generator copied for another painter holds the `Rgba8Unorm` pipeline and builds the
    /// other two itself, through the source it was given; the one it was copied from holds
    /// neither.
    ///
    /// Red-check: clone the `wide` or the `single` cell, or the source, in `copied_through`.
    #[test]
    fn a_copied_generator_builds_its_later_pipelines_through_its_own_source() {
        // An encoder asks the device for its queue, which lives as long as this handle.
        let (device, _queue) = noop_device_and_queue();
        let (theirs, own) = (PipelineSource::default(), PipelineSource::default());
        let first = GpuMipmapGenerator::new(theirs.ahead(&device));
        let copy = first.copied_through(&own);
        assert_eq!(own.modules().created(), 0, "the first pipeline is copied");

        let mut encoder = FrameEncoder::new(&device, None);
        for format in [WIDE_IMAGE_TEXTURE_FORMAT, wgpu::TextureFormat::R8Unorm] {
            let image = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 2,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            copy.encode(&device, &mut encoder, &image, 2);
        }
        assert!(copy.wide.get().is_some() && copy.single.get().is_some());
        assert!(first.wide.get().is_none() && first.single.get().is_none());
        assert_eq!(own.modules().created(), 1, "one module for both");
        assert_eq!(theirs.modules().created(), 1, "and none for the first");
    }
}
