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
use crate::device::pipeline_device::PipelineDevice;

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
    shader: wgpu::ShaderModule,
    /// The downsample pipeline of [`IMAGE_TEXTURE_FORMAT`].
    narrow: wgpu::RenderPipeline,
    /// The downsample pipeline of [`WIDE_IMAGE_TEXTURE_FORMAT`], shared by every clone
    /// and built by deferred warm-up or by the first wide image with a mip chain.
    wide: Arc<OnceLock<wgpu::RenderPipeline>>,
    driver_cache: Option<wgpu::PipelineCache>,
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
            shader: self.shader.clone(),
            narrow: self.narrow.clone(),
            wide: Arc::clone(&self.wide),
            driver_cache: self.driver_cache.clone(),
            mid_frame_builds: Cell::new(0),
            single: Arc::clone(&self.single),
        }
    }
}

impl GpuMipmapGenerator {
    /// The pipelines a generator builds with its library: the `Rgba8Unorm` one.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const PIPELINES: u32 = 1;

    pub(crate) fn new(gpu: PipelineDevice<'_>) -> Self {
        let device = gpu.device();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FLUI Mipmap Downsample Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::MIPMAP_DOWNSAMPLE,
            )),
        });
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
        let narrow = Self::pipeline(gpu, &pipeline_layout, &shader, IMAGE_TEXTURE_FORMAT);
        Self {
            layout,
            pipeline_layout,
            shader,
            narrow,
            wide: Arc::new(OnceLock::new()),
            driver_cache: gpu.owned_cache(),
            mid_frame_builds: Cell::new(0),
            single: Arc::new(OnceLock::new()),
        }
    }

    /// The downsample pipeline drawing into `format`.
    fn pipeline(
        gpu: PipelineDevice<'_>,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FLUI Mipmap Downsample Pipeline"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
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
                PipelineDevice::ahead(device, self.driver_cache.as_ref()),
                &self.pipeline_layout,
                &self.shader,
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
                    PipelineDevice::on_frame(
                        device,
                        self.driver_cache.as_ref(),
                        &self.mid_frame_builds,
                    ),
                    &self.pipeline_layout,
                    &self.shader,
                    WIDE_IMAGE_TEXTURE_FORMAT,
                )
            }),
            wgpu::TextureFormat::R8Unorm => self.single.get_or_init(|| {
                Self::pipeline(
                    PipelineDevice::ahead(device, self.driver_cache.as_ref()),
                    &self.pipeline_layout,
                    &self.shader,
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
