//! GPU box-filter mipmap pyramid generator.
//!
//! One fullscreen downsample pipeline per texture format and way of averaging, cloned
//! into the painter's [`TextureCache`](super::texture_cache::TextureCache). It generates
//! mip levels `1..mip_level_count` on the GPU by averaging the texels of the level before
//! two by two: each channel by itself where the texels are opaque or premultiplied, and
//! weighed by their alpha where they are straight. Every pipeline is created through the
//! context's `PipelineCache` (ADR-0456 §5): the plain `Rgba8Unorm` one, which the image
//! draws need, eagerly with `PipelineLibrary`, and the others ([`LaterPipelines`]) during
//! deferred warm-up, or lazily on-frame (counted in `pipeline_builds`) if drawn before
//! warm-up reaches them.

use std::sync::{Arc, OnceLock};

use super::texture_cache::{IMAGE_TEXTURE_FORMAT, WIDE_IMAGE_TEXTURE_FORMAT};
use crate::device::pipeline_device::{BuildCount, PipelineDevice, PipelineSource};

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

/// A texture whose level zero is uploaded and whose other levels are not generated yet.
pub(crate) struct PendingMipmaps {
    pub(crate) texture: wgpu::Texture,
    /// The levels the texture has, level zero included.
    pub(crate) levels: u32,
    /// Whether a translucent texel's colour is not multiplied by its alpha.
    pub(crate) straight: bool,
}

/// The downsample pipelines a generator does not build with its library, shared by every
/// clone of it.
#[derive(Default)]
struct LaterPipelines {
    /// [`IMAGE_TEXTURE_FORMAT`] with straight alpha: an image a shader or a material reads
    /// as it is given.
    straight: OnceLock<wgpu::RenderPipeline>,
    /// [`WIDE_IMAGE_TEXTURE_FORMAT`], whose texels are never premultiplied.
    wide: OnceLock<wgpu::RenderPipeline>,
    /// `R8Unorm`: a single-channel gain map drawn with a mip chain. No warm-up builds it.
    single: OnceLock<wgpu::RenderPipeline>,
}

pub(crate) struct GpuMipmapGenerator {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    /// The downsample pipeline of [`IMAGE_TEXTURE_FORMAT`] with opaque or premultiplied
    /// texels.
    plain: wgpu::RenderPipeline,
    later: Arc<LaterPipelines>,
    source: PipelineSource,
    mid_frame_builds: BuildCount,
}

impl Clone for GpuMipmapGenerator {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout.clone(),
            pipeline_layout: self.pipeline_layout.clone(),
            plain: self.plain.clone(),
            later: Arc::clone(&self.later),
            source: self.source.clone(),
            mid_frame_builds: BuildCount::default(),
        }
    }
}

impl GpuMipmapGenerator {
    /// The pipelines a generator builds with its library: the plain `Rgba8Unorm` one.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const PIPELINES: u32 = 1;

    /// A generator with this one's plain `Rgba8Unorm` pipeline that builds the others itself,
    /// through `source`: a clone shares them.
    #[cfg(test)]
    pub(crate) fn copied_through(&self, source: &PipelineSource) -> Self {
        Self {
            later: Arc::default(),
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
        let plain = Self::pipeline(gpu, &pipeline_layout, IMAGE_TEXTURE_FORMAT, false);
        Self {
            layout,
            pipeline_layout,
            plain,
            later: Arc::default(),
            source: gpu.owned_source(),
            mid_frame_builds: BuildCount::default(),
        }
    }

    /// The downsample pipeline drawing into `format`, weighing the texels by their alpha
    /// where it is `straight`.
    fn pipeline(
        gpu: PipelineDevice<'_>,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        straight: bool,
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
                entry_point: Some(if straight { "fs_straight" } else { "fs_plain" }),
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

    /// The pipelines a warm-up builds, each with the format it draws into; the
    /// [`WIDE_IMAGE_TEXTURE_FORMAT`] one only where the adapter renders and filters it.
    fn warmed(
        &self,
        can_mipmap_wide: bool,
    ) -> impl Iterator<Item = (&OnceLock<wgpu::RenderPipeline>, wgpu::TextureFormat)> {
        let wide = can_mipmap_wide.then_some((&self.later.wide, WIDE_IMAGE_TEXTURE_FORMAT));
        std::iter::once((&self.later.straight, IMAGE_TEXTURE_FORMAT)).chain(wide)
    }

    /// Whether every pipeline a warm-up builds is built.
    pub(crate) fn is_warm(&self, can_mipmap_wide: bool) -> bool {
        self.warmed(can_mipmap_wide)
            .all(|(cell, _)| cell.get().is_some())
    }

    /// Builds the next pipeline a warm-up owes ahead of the frames, through the context's
    /// pipeline cache, answering whether this call built one.
    pub(crate) fn warm_next(&self, device: &wgpu::Device, can_mipmap_wide: bool) -> bool {
        let mut built = false;
        for (cell, format) in self.warmed(can_mipmap_wide) {
            let _ = cell.get_or_init(|| {
                built = true;
                Self::pipeline(
                    self.source.ahead(device),
                    &self.pipeline_layout,
                    format,
                    true,
                )
            });
            if built {
                break;
            }
        }
        built
    }

    /// Takes from `other`, a generator of the same device, each pipeline this one and its
    /// clones have not built.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take_built(&self, other: &Self) {
        for (own, theirs) in [
            (&self.later.straight, &other.later.straight),
            (&self.later.wide, &other.later.wide),
            (&self.later.single, &other.later.single),
        ] {
            if let Some(pipeline) = theirs.get() {
                // One it built itself meanwhile stays.
                let _ = own.set(pipeline.clone());
            }
        }
    }

    /// Drains on-frame pipeline builds incurred by lazy [`Self::encode`] calls.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.mid_frame_builds.take()
    }

    /// Encodes the levels after level zero of `pending`'s texture onto the frame's active
    /// [`crate::device::encoder::FrameEncoder`] without an extra queue submission.
    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pending: &PendingMipmaps,
    ) {
        let PendingMipmaps {
            texture,
            levels,
            straight,
        } = pending;
        let mip_level_count = *levels;
        if mip_level_count <= 1 {
            return;
        }
        let format = texture.format();
        let (cell, straight) = match (format, *straight) {
            (IMAGE_TEXTURE_FORMAT, false) => (None, false),
            (IMAGE_TEXTURE_FORMAT, true) => (Some(&self.later.straight), true),
            // Opaque texels average alike with either.
            (WIDE_IMAGE_TEXTURE_FORMAT, _) => (Some(&self.later.wide), true),
            (wgpu::TextureFormat::R8Unorm, _) => (Some(&self.later.single), false),
            _ => {
                debug_assert!(
                    false,
                    "BUG: the image cache uploads only the image texture formats"
                );
                return;
            }
        };
        let pipeline = cell.map_or(&self.plain, |cell| {
            cell.get_or_init(|| {
                let gpu = self.source.on_frame(device, &self.mid_frame_builds);
                Self::pipeline(gpu, &self.pipeline_layout, format, straight)
            })
        });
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

    /// A texture of two levels, the second not generated.
    fn pending(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        straight: bool,
    ) -> PendingMipmaps {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        PendingMipmaps {
            texture,
            levels: 2,
            straight,
        }
    }

    /// One texture of every kind the cache asks levels of but the plain `Rgba8Unorm` one.
    const LATER: [(wgpu::TextureFormat, bool); 3] = [
        (IMAGE_TEXTURE_FORMAT, true),
        (WIDE_IMAGE_TEXTURE_FORMAT, true),
        (wgpu::TextureFormat::R8Unorm, false),
    ];

    /// A generator copied for another painter holds the plain `Rgba8Unorm` pipeline and builds
    /// the others itself, through the source it was given; the one it was copied from holds
    /// none of them.
    ///
    /// Red-check: clone the later pipelines, or the source, in `copied_through`.
    #[test]
    fn a_copied_generator_builds_its_later_pipelines_through_its_own_source() {
        // An encoder asks the device for its queue, which lives as long as this handle.
        let (device, _queue) = noop_device_and_queue();
        let (theirs, own) = (PipelineSource::default(), PipelineSource::default());
        let first = GpuMipmapGenerator::new(theirs.ahead(&device));
        let copy = first.copied_through(&own);

        let mut encoder = FrameEncoder::new(&device, None);
        copy.encode(
            &device,
            &mut encoder,
            &pending(&device, IMAGE_TEXTURE_FORMAT, false),
        );
        assert_eq!(own.modules().created(), 0, "the first pipeline is copied");

        for (format, straight) in LATER {
            copy.encode(&device, &mut encoder, &pending(&device, format, straight));
        }
        assert!(copy.is_warm(true) && copy.later.single.get().is_some());
        assert!(!first.is_warm(false) && first.later.wide.get().is_none());
        assert_eq!(own.modules().created(), 1, "one module for all");
        assert_eq!(theirs.modules().created(), 1, "and none for the first");
    }

    /// A pipeline a frame built is found by the generator the painter takes from the warm-up,
    /// so no frame after it builds the same one.
    ///
    /// Red-check: leave out a cell in `take_built`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_generator_takes_the_pipelines_a_frame_built() {
        let (device, _queue) = noop_device_and_queue();
        let source = PipelineSource::default();
        let drawn_with = GpuMipmapGenerator::new(source.ahead(&device));
        let mut encoder = FrameEncoder::new(&device, None);
        let mut draw = |generator: &GpuMipmapGenerator| {
            for (format, straight) in LATER {
                generator.encode(&device, &mut encoder, &pending(&device, format, straight));
            }
            generator.take_pipeline_builds()
        };
        assert_eq!(
            draw(&drawn_with),
            3,
            "a frame before the warm-up builds each"
        );
        let warmed = GpuMipmapGenerator::new(source.ahead(&device));
        warmed.take_built(&drawn_with);
        assert_eq!(draw(&warmed), 0);
    }

    /// The warm-up builds the wide pipeline only where the adapter can draw with it, one
    /// pipeline a step.
    ///
    /// Red-check: drop the condition in `warmed`, or the `break` in `warm_next`.
    #[test]
    fn a_warm_up_builds_one_pipeline_a_step_and_the_wide_one_where_it_can_be_drawn() {
        let (device, _queue) = noop_device_and_queue();
        for (can_mipmap_wide, steps) in [(false, 1), (true, 2)] {
            let source = PipelineSource::default();
            let generator = GpuMipmapGenerator::new(source.ahead(&device));
            for _ in 0..steps {
                assert!(!generator.is_warm(can_mipmap_wide));
                assert!(generator.warm_next(&device, can_mipmap_wide));
            }
            assert!(generator.is_warm(can_mipmap_wide));
            assert!(!generator.warm_next(&device, can_mipmap_wide));
            assert_eq!(generator.later.wide.get().is_some(), can_mipmap_wide);
        }
    }
}
