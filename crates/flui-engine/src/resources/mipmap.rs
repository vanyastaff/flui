//! GPU box-filter mipmap pyramid generator.
//!
//! One fullscreen downsample pipeline per texture format and way of averaging
//! ([`MipmapPipeline`]). The [`TextureCache`](super::texture_cache::TextureCache) generates mip
//! levels `1..mip_level_count` on the GPU as the mean of the texels each covers in the
//! level before: each channel by itself where the texels are opaque or premultiplied, and weighed by
//! their alpha where they are straight. That of a cut-out holds how much of each texel is there
//! (ADR-0585). A draw finds its pipeline as every other does
//! (ADR-0513 §2): a warm-up built it, or the frame does.

use std::{cell::OnceCell, num::NonZeroU8};

use super::texture_cache::{IMAGE_TEXTURE_FORMAT, WIDE_IMAGE_TEXTURE_FORMAT};
use crate::device::{
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::{BuildCount, PipelineDevice, PipelineSource},
    pipeline_table::GroupLayout,
};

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
    /// The image's sides in level zero. Texels past them repeat its edge and are averaged into
    /// no level: fewer than sixteen a side.
    pub(crate) image: [u32; 2],
    /// The levels the texture has, level zero included.
    pub(crate) levels: u32,
    /// Whether a translucent texel's colour is not multiplied by its alpha.
    pub(crate) straight: bool,
    /// The least alpha of a texel that is there, where the levels hold the share of a cut-out.
    pub(crate) cutoff: Option<NonZeroU8>,
}

/// How many texels of level `mip` the repeats past `image` take along each side of a texture of
/// `size`, as `vs_main` reads them above the two low bits of a vertex index: in steps of 1/256 texel,
/// twelve bits an axis.
fn packed_repeats(size: [u32; 2], image: [u32; 2], mip: u32) -> u32 {
    let [across, down] = [0, 1].map(|axis| {
        let repeats = u64::from(size[axis].saturating_sub(image[axis]));
        debug_assert!(repeats < 16, "BUG: repeats fill the rest of a cell");
        let level = u64::from((size[axis] >> mip).max(1));
        // Below 16 * 256, so it fits its bits.
        ((repeats * level * 256) / u64::from(size[axis])).min(0xfff) as u32
    });
    (across | (down << 12)) << 2
}

/// A downsample pipeline, by the format it draws into and how it averages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MipmapPipeline {
    /// [`IMAGE_TEXTURE_FORMAT`] with opaque or premultiplied texels: what the image draws
    /// need.
    Plain,
    /// [`IMAGE_TEXTURE_FORMAT`] with straight alpha: an image a shader or a material reads
    /// as it is given.
    Straight,
    /// [`WIDE_IMAGE_TEXTURE_FORMAT`], whose texels are never premultiplied; opaque ones
    /// average alike either way.
    Wide,
    /// The levels of a cut-out in [`IMAGE_TEXTURE_FORMAT`], premultiplied: how much of each texel is
    /// there, and its colour (ADR-0585).
    Covered,
    /// The same in [`WIDE_IMAGE_TEXTURE_FORMAT`], premultiplied too, though level zero is not.
    WideCovered,
    /// `R8Unorm`: a single-channel gain map drawn with a mip chain. No warm-up builds it.
    Single,
}

impl MipmapPipeline {
    const COUNT: usize = 6;

    /// The pipelines a warm-up builds beside [`Self::Plain`]; the wide ones only where the
    /// adapter renders and filters its format.
    pub(crate) fn later(can_mipmap_wide: bool) -> impl Iterator<Item = Self> {
        [Self::Straight, Self::Covered].into_iter().chain(
            [Self::Wide, Self::WideCovered]
                .into_iter()
                .filter(move |_| can_mipmap_wide),
        )
    }

    /// The pipeline for a texture of `format`; `None` for one the image cache uploads no
    /// mip chain of.
    fn of(format: wgpu::TextureFormat, straight: bool) -> Option<Self> {
        match (format, straight) {
            (IMAGE_TEXTURE_FORMAT, false) => Some(Self::Plain),
            (IMAGE_TEXTURE_FORMAT, true) => Some(Self::Straight),
            (WIDE_IMAGE_TEXTURE_FORMAT, _) => Some(Self::Wide),
            (wgpu::TextureFormat::R8Unorm, _) => Some(Self::Single),
            _ => None,
        }
    }

    /// The pipeline of the levels of a cut-out in this one's format.
    const fn covered(self) -> Self {
        match self {
            Self::Wide => Self::WideCovered,
            _ => Self::Covered,
        }
    }

    /// Finds or creates the pipeline, whose group 0 is [`bind_group_layout`].
    pub(crate) fn find(self, gpu: PipelineDevice<'_>) -> wgpu::RenderPipeline {
        let (format, entry_point) = match self {
            Self::Plain => (IMAGE_TEXTURE_FORMAT, "fs_plain"),
            Self::Straight => (IMAGE_TEXTURE_FORMAT, "fs_straight"),
            Self::Wide => (WIDE_IMAGE_TEXTURE_FORMAT, "fs_straight"),
            Self::Covered => (IMAGE_TEXTURE_FORMAT, "fs_covered"),
            Self::WideCovered => (WIDE_IMAGE_TEXTURE_FORMAT, "fs_straight_covered"),
            Self::Single => (wgpu::TextureFormat::R8Unorm, "fs_plain"),
        };
        reduction_pipeline(gpu, format, entry_point)
    }
}

/// The pipeline that averages the premultiplied texels of a texture of `format`, a target the engine
/// drew itself: what [`GpuMipmapGenerator::encode_with`] takes.
pub(crate) fn premultiplied_pipeline(
    gpu: PipelineDevice<'_>,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    reduction_pipeline(gpu, format, "fs_plain")
}

/// Finds or creates the pipeline of a level of `format`, whose group 0 is [`bind_group_layout`].
fn reduction_pipeline(
    gpu: PipelineDevice<'_>,
    format: wgpu::TextureFormat,
    entry_point: &str,
) -> wgpu::RenderPipeline {
    let layout = gpu.pipeline_layout(
        "FLUI Mipmap PipelineLayout",
        &[Some(&bind_group_layout(gpu))],
    );
    let shader = gpu.shader(
        "FLUI Mipmap Downsample Shader",
        crate::shaders::MIPMAP_DOWNSAMPLE,
    );
    gpu.render_pipeline(
        &layout,
        &PipelineDescriptor {
            label: "FLUI Mipmap Downsample Pipeline",
            vertex: Stage::new(&shader, "vs_main"),
            buffers: &[],
            fragment: Some((
                Stage::new(&shader, entry_point),
                &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            )),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
        },
    )
}

/// The level before the one a draw writes, and the sampler that reads it.
fn bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "FLUI Mipmap BindGroupLayout",
        &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    )
}

/// Reads the mean of four texels at the corner they share.
const BETWEEN_TEXELS: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("FLUI Mipmap Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Linear,
    min_filter: wgpu::FilterMode::Linear,
    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
    lod_min_clamp: 0.0,
    lod_max_clamp: 0.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};

/// Draws the mip levels of the images a cache uploads.
pub(crate) struct GpuMipmapGenerator {
    source: PipelineSource,
    demanded: BuildCount,
    layout: GroupLayout,
    sampler: wgpu::Sampler,
    pipelines: [OnceCell<wgpu::RenderPipeline>; MipmapPipeline::COUNT],
}

impl GpuMipmapGenerator {
    /// A generator that finds its pipelines through `source`, of `device`.
    pub(crate) fn new(device: &wgpu::Device, source: PipelineSource) -> Self {
        Self {
            layout: bind_group_layout(source.ahead(device)),
            sampler: device.create_sampler(&BETWEEN_TEXELS),
            source,
            demanded: BuildCount::default(),
            pipelines: Default::default(),
        }
    }

    /// How many pipelines were not ready when a frame drew with them, since this was last
    /// asked.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.demanded.take()
    }

    /// Encodes the levels after level zero of `pending`'s texture onto the frame's active
    /// [`crate::device::encoder::FrameEncoder`] without an extra queue submission.
    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pending: &PendingMipmaps,
    ) {
        if pending.levels <= 1 {
            return;
        }
        let Some(kind) = MipmapPipeline::of(pending.texture.format(), pending.straight) else {
            debug_assert!(
                false,
                "BUG: the image cache uploads only the image texture formats"
            );
            return;
        };
        debug_assert!(
            pending.cutoff.is_none() || kind != MipmapPipeline::Straight,
            "BUG: an image of eight bits is premultiplied for a cut-out"
        );
        let kind = if pending.cutoff.is_some() {
            kind.covered()
        } else {
            kind
        };
        let pipeline = self.pipelines[kind as usize]
            .get_or_init(|| kind.find(self.source.on_frame(device, &self.demanded)));
        self.encode_with(pipeline, device, encoder, pending);
    }

    /// Encodes the levels as [`Self::encode`] does, by `pipeline`, for a texture of a format no
    /// image has.
    pub(crate) fn encode_with(
        &self,
        pipeline: &wgpu::RenderPipeline,
        device: &wgpu::Device,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pending: &PendingMipmaps,
    ) {
        let PendingMipmaps {
            texture,
            image,
            levels: mip_level_count,
            cutoff,
            ..
        } = pending;
        let mip_level_count = *mip_level_count;
        if mip_level_count <= 1 {
            return;
        }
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
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&views[dst_mip - 1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(
                "FLUI Mipmap Downsample Pass",
                &wgpu::RenderPassDescriptor {
                    label: None,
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
                },
            );
            // The levels after the first are means of shares.
            let cutoff = cutoff.filter(|_| dst_mip == 1).map_or(0, NonZeroU8::get);
            let cutoff = u32::from(cutoff);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            let corners = packed_repeats(
                [texture.width(), texture.height()],
                *image,
                dst_mip as u32 - 1,
            );
            pass.draw(corners..corners + 3, cutoff..cutoff + 1);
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
            image: [4, 4],
            levels: 2,
            straight,
            cutoff: None,
        }
    }

    /// One texture of every kind the cache asks levels of but the plain `Rgba8Unorm` one.
    const LATER: [(wgpu::TextureFormat, bool); 3] = [
        (IMAGE_TEXTURE_FORMAT, true),
        (WIDE_IMAGE_TEXTURE_FORMAT, true),
        (wgpu::TextureFormat::R8Unorm, false),
    ];

    /// A pipeline one generator had to wait for is ready for every other of the device, and one
    /// generator asks the device's table once.
    ///
    /// Red-check: have each generator find its pipelines in a table of its own,
    /// and the second generator builds three.
    /// ```diff
    /// src/resources/mipmap.rs
    /// -            .get_or_init(|| kind.find(self.source.on_frame(device, &self.demanded)));
    /// +            .get_or_init(|| kind.find(PipelineSource::default().on_frame(device, &self.demanded)));
    /// ```
    #[test]
    fn a_generator_finds_the_pipelines_another_built() {
        // An encoder asks the device for its queue, which lives as long as this handle.
        let (device, _queue) = noop_device_and_queue();
        let source = PipelineSource::default();
        let mut encoder = FrameEncoder::new(&device, None);
        let mut draw = |generator: &GpuMipmapGenerator| {
            for (format, straight) in LATER {
                generator.encode(&device, &mut encoder, &pending(&device, format, straight));
            }
            generator.take_pipeline_builds()
        };
        let first = GpuMipmapGenerator::new(&device, source.clone());
        assert_eq!(draw(&first), 3);
        assert_eq!(draw(&first), 0);
        assert_eq!(draw(&GpuMipmapGenerator::new(&device, source.clone())), 0);
        assert_eq!(
            source.table().watch.take_compiled().len(),
            1,
            "one module for all"
        );
    }

    /// The warm-up asks for the wide pipelines only where the adapter can draw with them.
    ///
    /// Red-check: drop the condition in `MipmapPipeline::later`.
    /// ```diff
    /// src/resources/mipmap.rs
    /// -                .filter(move |_| can_mipmap_wide),
    /// +                .filter(|_| true),
    /// ```
    #[test]
    fn a_wide_pipeline_is_asked_for_ahead_only_where_it_can_be_drawn() {
        for can_mipmap_wide in [false, true] {
            assert_eq!(
                MipmapPipeline::later(can_mipmap_wide).any(|which| which == MipmapPipeline::Wide),
                can_mipmap_wide
            );
        }
    }
}
