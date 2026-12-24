//! 1D (`256x1`) and 3D (`dimension^3`) RGBA8 color lookup table filter passes.

use bytemuck::{Pod, Zeroable, cast_slice};
use flui_foundation::MemoryHolderKind;
use flui_painting::paint::{ColorLut, ColorLutKind};

use crate::{
    device::pipeline_device::PipelineDevice,
    filters::pass::{FilterSamplers, FullscreenPipelineSpec, create_fullscreen_replace_pipeline},
    graph::PassTarget,
    resources::GpuResources,
    resources::memory::{DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder},
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Lut1dUniforms {
    preserve_alpha: u32,
    _pad: [u32; 3],
}
const _: () = assert!(std::mem::size_of::<Lut1dUniforms>() == 16);

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Lut3dUniforms {
    dimension: f32,
    _pad: [f32; 3],
}
const _: () = assert!(std::mem::size_of::<Lut3dUniforms>() == 16);

/// Cached GPU texture and view for an uploaded [`ColorLut`].
pub(crate) struct CachedLutGpu {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    is_3d: bool,
    dimension: u8,
    last_used_frame: u64,
}

impl CachedLutGpu {
    /// The bytes of the lookup texture: 256 `Rgba8` texels, or a cube of them.
    fn bytes(&self) -> u64 {
        if self.is_3d {
            u64::from(self.dimension).pow(3) * 4
        } else {
            256 * 4
        }
    }
}

const MAX_CACHED_LUTS: usize = 32;

/// Bounded LRU cache (`32` entries) of uploaded 1D and 3D GPU color lookup
/// textures keyed by `ColorLut::id()`: a cache-class holder of the memory
/// ledger (ADR-0461).
pub(crate) struct LutCache {
    entries: rustc_hash::FxHashMap<std::num::NonZeroU64, CachedLutGpu>,
    /// The ledger's draw tick now being drawn.
    frame: u64,
    /// The tables dropped since the last report, which work already
    /// submitted may still sample.
    dropped: DroppedBytes,
    texture_creations: u64,
}

impl LutCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: rustc_hash::FxHashMap::default(),
            frame: 0,
            dropped: DroppedBytes::default(),
            texture_creations: 0,
        }
    }

    pub(crate) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
    }

    pub(crate) fn get_or_upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: &ColorLut,
    ) -> &CachedLutGpu {
        let key = lut.id();
        if !self.entries.contains_key(&key)
            && self.entries.len() >= MAX_CACHED_LUTS
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used_frame)
                .map(|(&k, _)| k)
            && let Some(removed) = self.entries.remove(&oldest_key)
        {
            self.dropped.add(MemoryClass::Cache, removed.bytes());
        }
        let frame = self.frame;
        let creations = &mut self.texture_creations;
        let cached = self.entries.entry(key).or_insert_with(|| {
            *creations = creations.saturating_add(1);
            upload_lut(device, queue, lut, frame)
        });
        cached.last_used_frame = frame;
        cached
    }

    fn bytes(&self) -> u64 {
        self.entries.values().map(CachedLutGpu::bytes).sum()
    }
}

impl MemoryHolder for LutCache {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.bytes();
        report.held(MemoryHolderKind::ColorLuts, MemoryClass::Cache, bytes);
        report.dropped(MemoryHolderKind::ColorLuts, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.frame = now.count();
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        self.entries
            .values()
            .map(|entry| DrawTick::from_count(entry.last_used_frame))
            .filter(|tick| *tick < now)
            .min()
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> Evicted {
        if class != MemoryClass::Cache {
            return Evicted::default();
        }
        // At most 32 entries: every one older than `before` goes at once.
        let held = self.bytes();
        self.entries
            .retain(|_, entry| entry.last_used_frame >= before.count());
        if self.entries.is_empty() {
            self.entries.shrink_to_fit();
        }
        let bytes = held - self.bytes();
        self.dropped.add(MemoryClass::Cache, bytes);
        Evicted { bytes }
    }
}

/// Pre-compiled AOT pipelines for 1D and 3D LUT color grading.
#[derive(Clone)]
pub(crate) struct LutPipeline {
    pub(crate) pipeline_1d: wgpu::RenderPipeline,
    pub(crate) pipeline_3d: wgpu::RenderPipeline,
    pub(crate) layout_1d: wgpu::BindGroupLayout,
    pub(crate) layout_3d: wgpu::BindGroupLayout,
    pub(crate) sampler: wgpu::Sampler,
}

impl LutPipeline {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samplers: &FilterSamplers,
    ) -> Self {
        let device = gpu.device();

        let make_layout = |label: &'static str, view_dimension: wgpu::TextureViewDimension| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: std::num::NonZeroU64::new(16),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            })
        };

        let layout_1d = make_layout("LUT 1D Bind Group Layout", wgpu::TextureViewDimension::D2);
        let layout_3d = make_layout("LUT 3D Bind Group Layout", wgpu::TextureViewDimension::D3);

        let pipeline_1d = create_fullscreen_replace_pipeline(
            gpu,
            FullscreenPipelineSpec {
                label: "LUT 1D Pipeline",
                bind_group_layouts: &[Some(&layout_1d)],
                shader: crate::shaders::LUT_1D,
                surface_format,
                constants: &[],
            },
        );
        let pipeline_3d = create_fullscreen_replace_pipeline(
            gpu,
            FullscreenPipelineSpec {
                label: "LUT 3D Pipeline",
                bind_group_layouts: &[Some(&layout_3d)],
                shader: crate::shaders::LUT_3D,
                surface_format,
                constants: &[],
            },
        );

        Self {
            pipeline_1d,
            pipeline_3d,
            layout_1d,
            layout_3d,
            sampler: samplers.linear.clone(),
        }
    }
}

fn upload_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: &ColorLut,
    frame: u64,
) -> CachedLutGpu {
    match lut.kind() {
        ColorLutKind::Lut1d(bytes) => {
            let size = wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI 1D Color LUT"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes.as_slice(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(1024),
                    rows_per_image: Some(1),
                },
                size,
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            CachedLutGpu {
                _texture: texture,
                view,
                is_3d: false,
                dimension: 0,
                last_used_frame: frame,
            }
        }
        ColorLutKind::Lut3d { dimension, texels } => {
            let dim = u32::from(*dimension);
            let row_bytes = dim * 4;
            let padded_row_bytes = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let size = wgpu::Extent3d {
                width: dim,
                height: dim,
                depth_or_array_layers: dim,
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI 3D Color LUT"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if padded_row_bytes == row_bytes {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    texels.as_ref(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes),
                        rows_per_image: Some(dim),
                    },
                    size,
                );
            } else {
                let mut staging = vec![0_u8; (padded_row_bytes * dim * dim) as usize];
                for z in 0..dim {
                    for y in 0..dim {
                        let src_off = ((z * dim + y) * row_bytes) as usize;
                        let dst_off = ((z * dim + y) * padded_row_bytes) as usize;
                        staging[dst_off..dst_off + row_bytes as usize]
                            .copy_from_slice(&texels[src_off..src_off + row_bytes as usize]);
                    }
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &staging,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded_row_bytes),
                        rows_per_image: Some(dim),
                    },
                    size,
                );
            }
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            });
            CachedLutGpu {
                _texture: texture,
                view,
                is_3d: true,
                dimension: *dimension,
                last_used_frame: frame,
            }
        }
    }
}

/// Disjoint GPU execution borrows for a LUT filter pass.
pub(crate) struct LutGpuEnv<'a> {
    pub luts: &'a mut LutCache,
    pub resources: &'a mut GpuResources,
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub encoder: &'a mut crate::device::encoder::FrameEncoder,
}

/// Map `source` through `lut` into `target`.
pub(crate) fn apply_lut(
    lut: &ColorLut,
    source: &wgpu::TextureView,
    target: &PassTarget,
    pipeline: &LutPipeline,
    env: LutGpuEnv<'_>,
) {
    let LutGpuEnv {
        luts,
        resources,
        device,
        queue,
        encoder,
    } = env;
    let cached_lut = luts.get_or_upload(device, queue, lut);
    let uniform_pool = resources.uniform_pool_mut();

    let uniform_slice = if cached_lut.is_3d {
        let u = Lut3dUniforms {
            dimension: f32::from(cached_lut.dimension),
            _pad: [0.0; 3],
        };
        uniform_pool.alloc(cast_slice(&[u]))
    } else {
        let u = Lut1dUniforms {
            preserve_alpha: 0,
            _pad: [0; 3],
        };
        uniform_pool.alloc(cast_slice(&[u]))
    };

    let (layout, render_pipeline, label) = if cached_lut.is_3d {
        (
            &pipeline.layout_3d,
            &pipeline.pipeline_3d,
            "FLUI 3D LUT Pass",
        )
    } else {
        (
            &pipeline.layout_1d,
            &pipeline.pipeline_1d,
            "FLUI 1D LUT Pass",
        )
    };

    encoder.count_bind_group_creations(1);
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&cached_lut.view),
            },
        ],
    });

    let mut pass = encoder.begin_named_pass(
        label,
        &wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.view,
                resolve_target: None,
                depth_slice: None,
                ops: target.ops,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        },
    );
    pass.set_pipeline(render_pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::ColorLut;

    use super::{LutCache, MAX_CACHED_LUTS};
    use crate::{
        device::domain::SubmissionSerial,
        resources::memory::{DrawTick, MemoryClass, MemoryHolder, MemoryLedger},
    };

    fn make_lut() -> ColorLut {
        ColorLut::try_from_1d_rgba8([0_u8; 1024]).expect("valid 1D LUT")
    }

    #[test]
    fn lut_cache_evicts_oldest_over_capacity_and_reclaims_by_recency() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut ledger = MemoryLedger::default();
        let mut cache = LutCache::new();

        let promoted = make_lut();
        let promoted_key = promoted.id();
        let _ = cache.get_or_upload(&device, &queue, &promoted);

        next_draw(&mut ledger, &mut cache);
        let mut warm = Vec::with_capacity(MAX_CACHED_LUTS);
        for _ in 0..(MAX_CACHED_LUTS - 1) {
            let lut = make_lut();
            let _ = cache.get_or_upload(&device, &queue, &lut);
            warm.push(lut);
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_LUTS);

        // Frame 2: re-touch `promoted` at full capacity; must not evict on a hit,
        // and must promote `promoted` ahead of untouched frame-1 `warm` entries.
        next_draw(&mut ledger, &mut cache);
        let _ = cache.get_or_upload(&device, &queue, &promoted);
        assert_eq!(
            cache.entries.len(),
            MAX_CACHED_LUTS,
            "cache hit at full capacity must not evict an entry"
        );

        let extra = make_lut();
        let extra_key = extra.id();
        let _ = cache.get_or_upload(&device, &queue, &extra);
        assert_eq!(cache.entries.len(), MAX_CACHED_LUTS);
        assert!(
            cache.entries.contains_key(&promoted_key),
            "re-touched frame-0 LUT survives capacity eviction over frame-1 LUTs"
        );
        assert!(cache.entries.contains_key(&extra_key));
        assert_eq!(
            warm.iter()
                .filter(|lut| cache.entries.contains_key(&lut.id()))
                .count(),
            MAX_CACHED_LUTS - 2,
            "one frame-1 LUT is evicted when inserting the 33rd entry"
        );

        // Advance to frame 4 (`cutoff = 4 - 2 = 2`) and touch `extra` at frame 4:
        // `promoted` sits at draw 2 while the remaining `warm` entries sit one
        // draw below.
        next_draw(&mut ledger, &mut cache);
        next_draw(&mut ledger, &mut cache);
        let _ = cache.get_or_upload(&device, &queue, &extra);
        assert_eq!(cache.entries.len(), MAX_CACHED_LUTS);

        let done = SubmissionSerial::default();
        ledger.sweep(done, done);
        assert_eq!(
            ledger.measure(&mut [&mut cache]).cache,
            MAX_CACHED_LUTS as u64 * 1024
        );
        let before = DrawTick::from_count(2);
        let _ = cache.evict_oldest(MemoryClass::Cache, before, u64::MAX);
        assert_eq!(cache.entries.len(), 2);
        assert!(
            cache.entries.contains_key(&promoted_key),
            "an entry used at the cut survives"
        );
        assert!(cache.entries.contains_key(&extra_key));
        assert!(
            warm.iter()
                .all(|lut| !cache.entries.contains_key(&lut.id())),
            "the LUTs used before the cut are evicted"
        );
        let _ = ledger.measure(&mut [&mut cache]);
        ledger.sweep(done, done);
        assert_eq!(ledger.measure(&mut [&mut cache]).cache, 2 * 1024);

        let after = DrawTick::from_count(u64::MAX);
        let _ = cache.evict_oldest(MemoryClass::Cache, after, u64::MAX);
        assert_eq!(cache.entries.len(), 0);
        assert_eq!(cache.entries.capacity(), 0);
        let _ = ledger.measure(&mut [&mut cache]);
        ledger.sweep(done, done);
        assert_eq!(ledger.measure(&mut [&mut cache]).cache, 0);
    }

    fn next_draw(ledger: &mut MemoryLedger, cache: &mut LutCache) {
        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
    }
}
