//! Lazy, bounded 3D GPU mesh cache, fallback material textures, shadow-map
//! target, and idle attachment reclamation.
//!
//! The meshes are a cache-class holder of the memory ledger (ADR-0461), the
//! attachments and the shadow map a transient one, which the ledger's one
//! order evicts and which go after 60 draws unused.

use std::num::NonZeroU64;

use flui_foundation::MemoryHolderKind;
use flui_painting::scene3d::{Mesh3d, Vertex3d};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

use crate::graph::RenderGraph;
use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder,
};

use super::{DEPTH_FORMAT, SHADOW_MAP_SIZE, uniforms::GpuVertex3d};

/// Maximum cached `Mesh3d` GPU vertex/index buffer pairs retained.
const MAX_CACHED_MESHES: usize = 256;
/// Draws an MSAA / depth / WBOIT attachment or the shadow map can stay unused
/// before the memory pass evicts it.
const MAX_ATTACHMENT_IDLE_FRAMES: u64 = 60;

pub(super) struct CachedGpuMesh {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) index_count: u32,
    pub(super) byte_size: usize,
    pub(super) last_used_frame: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct AttachmentKey {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: wgpu::TextureFormat,
    pub(super) samples: u32,
}

const MAX_CACHED_ATTACHMENTS: usize = 4;

/// The bytes of the shadow map.
fn shadow_map_bytes() -> u64 {
    u64::from(SHADOW_MAP_SIZE) * u64::from(SHADOW_MAP_SIZE) * 4
}

/// The bytes of an attachment of `key`, every sample counted.
fn attachment_bytes(key: &AttachmentKey) -> u64 {
    let texel = u64::from(key.format.block_copy_size(None).unwrap_or(4));
    u64::from(key.width) * u64::from(key.height) * texel * u64::from(key.samples)
}

pub(super) struct CachedAttachment {
    _texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    last_used_frame: u64,
}

/// Bounded LRU cache of reusable 3D render target attachments, so a frame with
/// multiple 3D viewports of different sizes or MSAA sample counts keeps each
/// viewport's attachment resident instead of recreating GPU textures every frame.
#[derive(Default)]
pub(super) struct AttachmentCache {
    entries: crate::resources::small_lru::SmallLru<
        AttachmentKey,
        CachedAttachment,
        MAX_CACHED_ATTACHMENTS,
    >,
    /// The bytes of the attachments dropped since the last report, pushed
    /// out of the full cache or evicted, which work already submitted may
    /// still read.
    dropped: u64,
    pending_creations: u64,
    #[cfg(all(test, feature = "testing"))]
    creations: u64,
}

impl AttachmentCache {
    pub(super) fn ensure(
        &mut self,
        device: &wgpu::Device,
        label: &'static str,
        key: AttachmentKey,
        bindable: bool,
        frame: u64,
    ) -> &wgpu::TextureView {
        // A full cache pushes its least recently used attachment out, the
        // last of the iteration, to make room for a missing one.
        if self.entries.len() == MAX_CACHED_ATTACHMENTS
            && !self.entries.iter().any(|(held, _)| *held == key)
            && let Some((victim, _)) = self.entries.iter().last()
        {
            self.dropped = self.dropped.saturating_add(attachment_bytes(victim));
        }
        let pending_creations = &mut self.pending_creations;
        #[cfg(all(test, feature = "testing"))]
        let creations = &mut self.creations;
        let entry = self.entries.get_or_insert_with(
            &key,
            || key,
            || {
                let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
                if bindable {
                    usage |= wgpu::TextureUsages::TEXTURE_BINDING;
                }
                *pending_creations = pending_creations.saturating_add(1);
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: key.width,
                        height: key.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: key.samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: key.format,
                    usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                #[cfg(all(test, feature = "testing"))]
                {
                    *creations += 1;
                }
                CachedAttachment {
                    _texture: texture,
                    view,
                    last_used_frame: frame,
                }
            },
        );
        entry.last_used_frame = frame;
        &entry.view
    }

    /// Drops the attachments last used before `before`; answers whether it
    /// dropped any.
    pub(super) fn evict_before(&mut self, before: u64) -> bool {
        let held = self.bytes();
        let dropped = self.entries.retain(|_, att| att.last_used_frame >= before);
        self.dropped = self
            .dropped
            .saturating_add(held.saturating_sub(self.bytes()));
        dropped
    }

    /// The draw count of the least recently used attachment.
    fn oldest(&self) -> Option<u64> {
        self.entries
            .iter()
            .map(|(_, att)| att.last_used_frame)
            .min()
    }

    /// The bytes of the cached attachments, every sample counted.
    fn bytes(&self) -> u64 {
        self.entries
            .iter()
            .map(|(key, _)| attachment_bytes(key))
            .sum()
    }

    /// The bytes dropped since the last call.
    fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(super) struct FallbackTextures {
    pub(super) white_view: wgpu::TextureView,
    pub(super) default_mr_view: wgpu::TextureView,
    pub(super) flat_normal_view: wgpu::TextureView,
    pub(super) dummy_shadow_view: wgpu::TextureView,
    /// The split-sum DFG table (ADR-0435 §3), uploaded once with these.
    pub(super) dfg_view: wgpu::TextureView,
    _textures: [wgpu::Texture; 5],
}

pub(super) struct MaterialViews {
    pub(super) base: Option<wgpu::TextureView>,
    pub(super) base_range: Option<crate::resources::image_range::ImageRangeBinding>,
    pub(super) is_live_premul: bool,
    pub(super) metallic_roughness: Option<wgpu::TextureView>,
    pub(super) normal: Option<wgpu::TextureView>,
}

/// Persistent 3D mesh buffer cache, lazy fallback PBR textures, lazy shadow-map
/// target, reusable MSAA / Depth / WBOIT attachments, and warm-frame scratch
/// vectors owned by [`crate::resources::GpuResources`].
pub(crate) struct Scene3dResources {
    pub(super) meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    /// Current-frame overflow meshes when a single frame exceeds `MAX_CACHED_MESHES`,
    /// keeping persistent `meshes` within cap while never dropping draws in the
    /// active frame.
    pub(super) frame_overflow_meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    total_mesh_bytes: usize,
    /// The ledger's draw tick now being drawn.
    current_frame: u64,
    /// The meshes and the shadow map dropped since the last report, which
    /// work already submitted may still read; the attachment caches keep
    /// their own.
    dropped: DroppedBytes,
    fallbacks: Option<FallbackTextures>,
    shadow_map: Option<(wgpu::Texture, wgpu::TextureView, u64)>,
    pub(super) shadow_sampler: wgpu::Sampler,
    pub(super) linear_repeat_sampler: wgpu::Sampler,
    /// Bilinear and clamped to the edge: the DFG table's sampler.
    pub(super) clamp_linear_sampler: wgpu::Sampler,
    pub(super) msaa_color: AttachmentCache,
    pub(super) depth_attachment: AttachmentCache,
    pub(super) wboit_accum: AttachmentCache,
    pub(super) wboit_reveal: AttachmentCache,
    /// The 4x WBOIT targets of a multisampled scene, resolved into
    /// `wboit_accum` and `wboit_reveal`.
    pub(super) wboit_accum_msaa: AttachmentCache,
    pub(super) wboit_reveal_msaa: AttachmentCache,
    pub(super) graph: RenderGraph,
    /// Prepared recordings handed back after they were encoded, so their
    /// vectors keep their capacity across frames.
    pub(super) spare_recordings: Vec<super::recording::Scene3dRecording>,
    /// Live surfaces a prepared recording samples, kept out of the pool until
    /// that recording is ordered in the frame (ADR-0432).
    pub(crate) held_live: Vec<crate::resources::texture_pool::PooledTexture>,
    /// Scratch: a scene's region of the frame buffer before its one write.
    pub(super) region_bytes: Vec<u8>,
    /// Scratch: groups a scene's instances into batches.
    pub(super) batcher: super::batches::InstanceBatcher,
    /// The buffer every scene of a frame writes its region into (ADR-0434).
    pub(super) frame_data: super::frame_data::FrameData,
    /// The bind groups scenes draw with, kept across frames (ADR-0434).
    pub(super) bind_groups: super::bindings::BindGroupCache,
    /// The worker that records prepared scenes beside the replay (ADR-0432).
    pub(super) encode_worker:
        crate::device::encode_worker::EncodeWorker<super::recording::Scene3dRecording>,
    /// Whether a top-level scene is prepared ahead of the walk and recorded
    /// on the encode worker; off, every scene records in place.
    pub(super) parallel_encoding: bool,
    pub(super) opaque_cards: Vec<(bool, wgpu::BindGroup)>,
    pub(super) wboit_cards: Vec<(bool, wgpu::BindGroup)>,
    pub(super) live_textures: Vec<Option<crate::resources::texture_pool::PooledTexture>>,
    pub(super) mat_views: Vec<MaterialViews>,
    pub(super) rendered_cards: Vec<Option<crate::resources::texture_pool::PooledTexture>>,
    /// Viewports and card surfaces recorded at a side above the size limit
    /// since the last report (`RasterCounters::scene3d_viewports_clamped`).
    pub(super) viewports_clamped: u64,
    texture_creations: u64,
    /// The 3D passes scenes prepared, for a test to read.
    #[cfg(all(test, feature = "testing"))]
    pub(super) passes_prepared: u64,
}

impl Scene3dResources {
    /// Creates `Scene3dResources` with zero GPU textures allocated up front;
    /// fallback textures and shadow maps are created lazily on first 3D draw.
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI Scene3d Shadow Comparison Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let linear_repeat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI Scene3d Trilinear Repeat Sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let clamp_linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI Scene3d Bilinear Clamp Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            meshes: FxHashMap::default(),
            frame_overflow_meshes: FxHashMap::default(),
            total_mesh_bytes: 0,
            current_frame: 0,
            dropped: DroppedBytes::default(),
            fallbacks: None,
            shadow_map: None,
            shadow_sampler,
            linear_repeat_sampler,
            clamp_linear_sampler,
            msaa_color: AttachmentCache::default(),
            depth_attachment: AttachmentCache::default(),
            wboit_accum: AttachmentCache::default(),
            wboit_reveal: AttachmentCache::default(),
            wboit_accum_msaa: AttachmentCache::default(),
            wboit_reveal_msaa: AttachmentCache::default(),
            graph: RenderGraph::default(),
            spare_recordings: Vec::new(),
            held_live: Vec::new(),
            region_bytes: Vec::new(),
            batcher: super::batches::InstanceBatcher::default(),
            frame_data: super::frame_data::FrameData::default(),
            bind_groups: super::bindings::BindGroupCache::default(),
            encode_worker: crate::device::encode_worker::EncodeWorker::default(),
            parallel_encoding: true,
            opaque_cards: Vec::new(),
            wboit_cards: Vec::new(),
            live_textures: Vec::new(),
            mat_views: Vec::new(),
            rendered_cards: Vec::new(),
            viewports_clamped: 0,
            texture_creations: 0,
            #[cfg(all(test, feature = "testing"))]
            passes_prepared: 0,
        }
    }

    pub(crate) fn count_viewports_clamped(&mut self, textures: u64) {
        self.viewports_clamped = self.viewports_clamped.saturating_add(textures);
    }

    /// The viewports clamped since the last call.
    pub(crate) fn take_viewports_clamped(&mut self) -> u64 {
        std::mem::take(&mut self.viewports_clamped)
    }

    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
            .saturating_add(std::mem::take(&mut self.msaa_color.pending_creations))
            .saturating_add(std::mem::take(&mut self.depth_attachment.pending_creations))
            .saturating_add(std::mem::take(&mut self.wboit_accum.pending_creations))
            .saturating_add(std::mem::take(&mut self.wboit_reveal.pending_creations))
            .saturating_add(std::mem::take(&mut self.wboit_accum_msaa.pending_creations))
            .saturating_add(std::mem::take(
                &mut self.wboit_reveal_msaa.pending_creations,
            ))
    }

    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        self.bind_groups.take_creations()
    }

    /// The 3D passes scenes prepared since this resource was made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn passes_prepared(&self) -> u64 {
        self.passes_prepared
    }

    #[cfg(feature = "testing")]
    pub(crate) fn set_parallel_encoding(&mut self, enabled: bool) {
        self.parallel_encoding = enabled;
    }

    #[cfg(feature = "testing")]
    pub(crate) fn bind_groups_created(&self) -> u64 {
        self.bind_groups.created()
    }

    #[cfg(feature = "testing")]
    pub(crate) fn worker_recordings(&self) -> u64 {
        self.encode_worker.recorded()
    }

    /// Drops the attachments and the shadow map last used before `before`,
    /// and the bind groups over them; answers the bytes dropped.
    fn evict_attachments(&mut self, before: u64) -> u64 {
        let held = self.attachment_bytes();
        self.msaa_color.evict_before(before);
        self.depth_attachment.evict_before(before);
        let wboit_evicted =
            self.wboit_accum.evict_before(before) | self.wboit_reveal.evict_before(before);
        self.wboit_accum_msaa.evict_before(before);
        self.wboit_reveal_msaa.evict_before(before);
        let shadow_evicted = self
            .shadow_map
            .as_ref()
            .is_some_and(|(_, _, used)| *used < before);
        if shadow_evicted {
            self.shadow_map = None;
            self.dropped.add(MemoryClass::Transient, shadow_map_bytes());
        }
        // A kept group holds the views it names alive: the evicted textures
        // are freed only once the groups over them go too.
        if shadow_evicted {
            self.bind_groups.forget_scene_groups();
        }
        if wboit_evicted {
            self.bind_groups.forget_wboit_resolve();
        }
        held - self.attachment_bytes()
    }

    /// Drops the meshes last used before `before`, the oldest first, until
    /// `need` bytes are gone; answers the bytes dropped.
    fn evict_meshes(&mut self, before: u64, need: u64) -> u64 {
        let mut freed = 0u64;
        while freed < need
            && let Some((&oldest_id, _)) = self
                .meshes
                .iter()
                .filter(|(_, entry)| entry.last_used_frame < before)
                .min_by_key(|(_, entry)| entry.last_used_frame)
        {
            if let Some(evicted) = self.meshes.remove(&oldest_id) {
                self.total_mesh_bytes = self.total_mesh_bytes.saturating_sub(evicted.byte_size);
                freed = freed.saturating_add(evicted.byte_size as u64);
                self.dropped
                    .add(MemoryClass::Cache, evicted.byte_size as u64);
            }
        }
        if self.meshes.is_empty() {
            self.meshes.shrink_to_fit();
        }
        freed
    }

    /// The bytes of the attachments and the shadow map.
    fn attachment_bytes(&self) -> u64 {
        let shadow = if self.shadow_map.is_some() {
            shadow_map_bytes()
        } else {
            0
        };
        [
            &self.msaa_color,
            &self.depth_attachment,
            &self.wboit_accum,
            &self.wboit_reveal,
            &self.wboit_accum_msaa,
            &self.wboit_reveal_msaa,
        ]
        .into_iter()
        .map(AttachmentCache::bytes)
        .sum::<u64>()
        .saturating_add(shadow)
    }

    /// The draw count of the least recently used attachment or shadow map.
    fn oldest_attachment(&self) -> Option<u64> {
        [
            &self.msaa_color,
            &self.depth_attachment,
            &self.wboit_accum,
            &self.wboit_reveal,
            &self.wboit_accum_msaa,
            &self.wboit_reveal_msaa,
        ]
        .into_iter()
        .filter_map(AttachmentCache::oldest)
        .chain(self.shadow_map.as_ref().map(|(_, _, used)| *used))
        .min()
    }

    /// Lets go of what a scene keeps between frames beyond its charged bytes:
    /// the bind groups, the frame buffer's room, the fallback textures and the
    /// scratch vectors. Called under critical memory pressure, between frames.
    pub(crate) fn release_scratch(&mut self) {
        self.frame_overflow_meshes.clear();
        self.bind_groups.clear();
        self.frame_data.reclaim();
        self.fallbacks = None;
        self.spare_recordings = Vec::new();
        self.region_bytes = Vec::new();
        self.batcher = super::batches::InstanceBatcher::default();
        self.opaque_cards = Vec::new();
        self.wboit_cards = Vec::new();
        self.live_textures = Vec::new();
        self.mat_views = Vec::new();
        self.rendered_cards = Vec::new();
    }

    pub(super) fn current_frame(&self) -> u64 {
        self.current_frame
    }

    pub(super) fn ensure_fallbacks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> &FallbackTextures {
        let creations = &mut self.texture_creations;
        self.fallbacks.get_or_insert_with(|| {
            *creations = creations.saturating_add(5);
            let make_1x1 =
                |label: &'static str, px: [u8; 4]| -> (wgpu::Texture, wgpu::TextureView) {
                    let size = wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    };
                    let tex = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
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
                            texture: &tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &px,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(4),
                            rows_per_image: Some(1),
                        },
                        size,
                    );
                    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                    (tex, view)
                };

            let (white_tex, white_view) = make_1x1("FLUI 3D Fallback White", [255, 255, 255, 255]);
            let (mr_tex, default_mr_view) = make_1x1("FLUI 3D Fallback MR", [0, 255, 255, 255]);
            let (nrm_tex, flat_normal_view) =
                make_1x1("FLUI 3D Fallback Normal", [128, 128, 255, 255]);

            let dummy_shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI Scene3d Fallback Shadow 1x1"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let dummy_shadow_view =
                dummy_shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let dfg_tex = super::dfg::create_dfg_texture(device, queue);
            let dfg_view = dfg_tex.create_view(&wgpu::TextureViewDescriptor::default());

            FallbackTextures {
                white_view,
                default_mr_view,
                flat_normal_view,
                dummy_shadow_view,
                dfg_view,
                _textures: [white_tex, mr_tex, nrm_tex, dummy_shadow_tex, dfg_tex],
            }
        })
    }

    pub(super) fn ensure_shadow_map(&mut self, device: &wgpu::Device) -> wgpu::TextureView {
        let frame = self.current_frame;
        let creations = &mut self.texture_creations;
        let entry = self.shadow_map.get_or_insert_with(|| {
            *creations = creations.saturating_add(1);
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI Scene3d Shadow Map"),
                size: wgpu::Extent3d {
                    width: SHADOW_MAP_SIZE,
                    height: SHADOW_MAP_SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view, frame)
        });
        entry.2 = frame;
        entry.1.clone()
    }

    /// Whether the mesh of `id` is resident this frame.
    pub(super) fn has_mesh(&self, id: &NonZeroU64) -> bool {
        self.meshes.contains_key(id) || self.frame_overflow_meshes.contains_key(id)
    }

    /// The buffers of a resident mesh, cloned for a recording.
    pub(super) fn mesh_buffers(&self, id: &NonZeroU64) -> Option<super::recording::MeshBuffers> {
        self.meshes
            .get(id)
            .or_else(|| self.frame_overflow_meshes.get(id))
            .map(|mesh| super::recording::MeshBuffers {
                vertex: mesh.vertex_buffer.clone(),
                index: mesh.index_buffer.clone(),
                index_count: mesh.index_count,
            })
    }

    pub(super) fn ensure_mesh(&mut self, device: &wgpu::Device, mesh: &Mesh3d) {
        let frame = self.current_frame;
        if let Some(existing) = self.meshes.get_mut(&mesh.id()) {
            existing.last_used_frame = frame;
            return;
        }
        if self.frame_overflow_meshes.contains_key(&mesh.id()) {
            return;
        }
        let vertex_bytes = mesh.vertices().len() * std::mem::size_of::<GpuVertex3d>();
        let index_bytes = std::mem::size_of_val(mesh.indices());
        let byte_size = vertex_bytes.saturating_add(index_bytes);

        while self.meshes.len() >= MAX_CACHED_MESHES && !self.meshes.is_empty() {
            // Never evict a mesh already uploaded or touched in the current frame.
            let Some((&oldest_id, _)) = self
                .meshes
                .iter()
                .filter(|(_, entry)| entry.last_used_frame < frame)
                .min_by_key(|(_, entry)| entry.last_used_frame)
            else {
                break;
            };
            if let Some(evicted) = self.meshes.remove(&oldest_id) {
                self.total_mesh_bytes = self.total_mesh_bytes.saturating_sub(evicted.byte_size);
                self.dropped
                    .add(MemoryClass::Cache, evicted.byte_size as u64);
            }
        }

        let gpu_verts = mesh
            .vertices()
            .iter()
            .map(
                |&Vertex3d {
                     position,
                     normal,
                     tangent,
                     uv,
                 }| GpuVertex3d {
                    position,
                    normal,
                    tangent,
                    uv,
                },
            )
            .collect::<Vec<_>>();
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("FLUI Mesh3d Vertex Buffer"),
            contents: bytemuck::cast_slice(&gpu_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("FLUI Mesh3d Index Buffer"),
            contents: bytemuck::cast_slice(mesh.indices()),
            usage: wgpu::BufferUsages::INDEX,
        });
        let gpu_mesh = CachedGpuMesh {
            vertex_buffer,
            index_buffer,
            index_count: mesh.indices().len() as u32,
            byte_size,
            last_used_frame: frame,
        };

        if self.meshes.len() < MAX_CACHED_MESHES {
            self.total_mesh_bytes = self.total_mesh_bytes.saturating_add(byte_size);
            self.meshes.insert(mesh.id(), gpu_mesh);
        } else {
            self.frame_overflow_meshes.insert(mesh.id(), gpu_mesh);
        }
    }

    pub(super) fn ensure_attachment<'a>(
        cache: &'a mut AttachmentCache,
        device: &wgpu::Device,
        label: &'static str,
        key: AttachmentKey,
        bindable: bool,
        frame: u64,
    ) -> &'a wgpu::TextureView {
        cache.ensure(device, label, key, bindable, frame)
    }
}

impl MemoryHolder for Scene3dResources {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let meshes = self.total_mesh_bytes as u64;
        report.held(MemoryHolderKind::SceneMeshes, MemoryClass::Cache, meshes);
        let attachments = self.attachment_bytes();
        report.held(
            MemoryHolderKind::SceneAttachments,
            MemoryClass::Transient,
            attachments,
        );
        let mut attachments = DroppedBytes::default();
        for cache in [
            &mut self.msaa_color,
            &mut self.depth_attachment,
            &mut self.wboit_accum,
            &mut self.wboit_reveal,
            &mut self.wboit_accum_msaa,
            &mut self.wboit_reveal_msaa,
        ] {
            attachments.add(MemoryClass::Transient, cache.take_dropped());
        }
        let mut meshes = DroppedBytes::default();
        std::mem::swap(&mut meshes, &mut self.dropped);
        // The shadow map is an attachment; the meshes the only cache bytes.
        let shadow = meshes.take(MemoryClass::Transient);
        attachments.add(MemoryClass::Transient, shadow);
        report.dropped(MemoryHolderKind::SceneAttachments, &mut attachments);
        report.dropped(MemoryHolderKind::SceneMeshes, &mut meshes);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        if now.count() == self.current_frame {
            return;
        }
        self.frame_overflow_meshes.clear();
        // The draw that ends is the one material groups were marked in.
        self.bind_groups.end_frame(self.current_frame);
        self.frame_data.end_frame();
        self.current_frame = now.count();
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        let oldest = match class {
            MemoryClass::Transient => self.oldest_attachment()?,
            MemoryClass::Cache => self
                .meshes
                .values()
                .map(|entry| entry.last_used_frame)
                .min()?,
            _ => return None,
        };
        let oldest = DrawTick::from_count(oldest);
        (oldest < now).then_some(oldest)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        let bytes = match class {
            MemoryClass::Transient => self.evict_attachments(before.count()),
            MemoryClass::Cache => self.evict_meshes(before.count(), need),
            _ => return Evicted::default(),
        };
        Evicted { bytes }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Transient).then_some(MAX_ATTACHMENT_IDLE_FRAMES)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    /// A shadow map and WBOIT targets evicted as idle take the kept groups
    /// over them along, so nothing holds the evicted textures alive.
    ///
    /// Red-check: drop the `forget_scene_groups` or the `forget_wboit_resolve`
    /// call from `evict_attachments` and a group outlives the texture it names.
    #[test]
    fn evicting_an_idle_shadow_map_or_wboit_target_drops_the_groups_over_it() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("Scene3d bind group eviction")
        else {
            return;
        };
        let mut resources = Scene3dResources::new(&device);
        let pipelines = crate::replay::scene3d::Scene3dPipelines::try_new(
            crate::device::pipeline_device::PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("the test device draws 3D");
        let shadow_view = resources.ensure_shadow_map(&device);
        let dfg_view = resources.ensure_fallbacks(&device, &queue).dfg_view.clone();
        let accum = Scene3dResources::ensure_attachment(
            &mut resources.wboit_accum,
            &device,
            "accum",
            AttachmentKey {
                width: 4,
                height: 4,
                format: super::super::WBOIT_ACCUM_FORMAT,
                samples: 1,
            },
            true,
            0,
        )
        .clone();
        let reveal = Scene3dResources::ensure_attachment(
            &mut resources.wboit_reveal,
            &device,
            "reveal",
            AttachmentKey {
                width: 4,
                height: 4,
                format: super::super::WBOIT_REVEAL_FORMAT,
                samples: 1,
            },
            true,
            0,
        )
        .clone();
        let region = resources.frame_data.write(
            &device,
            &queue,
            &[0; super::super::uniforms::SCENE_UNIFORMS_STRIDE as usize],
        );
        let layouts = super::super::bindings::GroupLayouts {
            shadow: &pipelines.shadow_bgl,
            scene: &pipelines.pbr_scene_bgl,
            material: &pipelines.pbr_material_bgl,
            wboit_resolve: &pipelines.wboit_resolve_bgl,
            shadow_sampler: &resources.shadow_sampler,
            material_sampler: &resources.linear_repeat_sampler,
            dfg_sampler: &resources.clamp_linear_sampler,
        };
        let _ =
            resources
                .bind_groups
                .scene(&device, &layouts, &region.buffer, &shadow_view, &dfg_view);
        let _ = resources
            .bind_groups
            .wboit_resolve(&device, &layouts, &accum, &reveal);
        assert_eq!(resources.bind_groups.held_groups(), (false, 1, true));

        let mut ledger = crate::resources::memory::MemoryLedger::default();
        for _ in 0..=MAX_ATTACHMENT_IDLE_FRAMES {
            ledger.advance_tick();
            resources.begin_draw(ledger.tick());
            let _ = crate::resources::memory::evict_aged(&ledger, &mut [&mut resources]);
        }
        assert!(resources.shadow_map.is_none() && resources.wboit_accum.is_empty());
        let _ = ledger.measure(&mut [&mut resources]);
        let done = crate::device::domain::SubmissionSerial::default();
        ledger.sweep(done, done);
        assert_eq!(ledger.measure(&mut [&mut resources]).transient, 0);
        assert_eq!(
            resources.bind_groups.held_groups(),
            (false, 0, false),
            "no kept group names an evicted texture"
        );
    }

    /// A frame buffer replaced by a larger one takes the kept groups over
    /// the old one along at the next scene, the shadow group included, so
    /// the old buffer is freed once the frame that used it has run.
    ///
    /// Red-check: drop the shadow group's buffer check from
    /// `BindGroupCache::scene` and the shadow group keeps the old buffer.
    #[test]
    fn a_replaced_frame_buffer_drops_the_groups_over_it() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("Scene3d frame buffer groups")
        else {
            return;
        };
        let mut resources = Scene3dResources::new(&device);
        let pipelines = crate::replay::scene3d::Scene3dPipelines::try_new(
            crate::device::pipeline_device::PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("the test device draws 3D");
        let shadow_view = resources.ensure_shadow_map(&device);
        let dfg_view = resources.ensure_fallbacks(&device, &queue).dfg_view.clone();
        let layouts = super::super::bindings::GroupLayouts {
            shadow: &pipelines.shadow_bgl,
            scene: &pipelines.pbr_scene_bgl,
            material: &pipelines.pbr_material_bgl,
            wboit_resolve: &pipelines.wboit_resolve_bgl,
            shadow_sampler: &resources.shadow_sampler,
            material_sampler: &resources.linear_repeat_sampler,
            dfg_sampler: &resources.clamp_linear_sampler,
        };
        let first = resources.frame_data.write(
            &device,
            &queue,
            &[0; super::super::uniforms::SCENE_UNIFORMS_STRIDE as usize],
        );
        let _ = resources
            .bind_groups
            .shadow(&device, &layouts, &first.buffer);
        let _ =
            resources
                .bind_groups
                .scene(&device, &layouts, &first.buffer, &shadow_view, &dfg_view);
        assert_eq!(resources.bind_groups.held_groups(), (true, 1, false));

        // Larger than the first buffer: the region takes a new one.
        let second = resources
            .frame_data
            .write(&device, &queue, &vec![0; 128 * 1024]);
        assert_ne!(
            first.buffer, second.buffer,
            "the region replaced the buffer"
        );
        let _ =
            resources
                .bind_groups
                .scene(&device, &layouts, &second.buffer, &shadow_view, &dfg_view);
        assert_eq!(
            resources.bind_groups.held_groups(),
            (false, 1, false),
            "only the new buffer's scene group is kept"
        );
    }

    #[test]
    fn attachment_cache_retains_multiple_viewports_without_thrashing() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("Scene3d AttachmentCache LRU")
        else {
            return;
        };
        let mut cache = AttachmentCache::default();
        let small = AttachmentKey {
            width: 32,
            height: 32,
            format: super::super::DEPTH_FORMAT,
            samples: 4,
        };
        let large = AttachmentKey {
            width: 64,
            height: 48,
            format: super::super::DEPTH_FORMAT,
            samples: 1,
        };

        for frame in 0..4_u64 {
            let _ = cache.ensure(&device, "depth", small, false, frame);
            let _ = cache.ensure(&device, "depth", large, false, frame);
        }
        assert_eq!(
            cache.creations, 2,
            "alternating two 3D viewports must reuse both attachments without recreating textures"
        );

        // Filling beyond MAX_CACHED_ATTACHMENTS evicts the least-recently-used entry.
        for i in 0..MAX_CACHED_ATTACHMENTS as u32 {
            let key = AttachmentKey {
                width: 16 + i,
                height: 16,
                format: super::super::DEPTH_FORMAT,
                samples: 1,
            };
            let _ = cache.ensure(&device, "depth", key, false, 10 + u64::from(i));
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_ATTACHMENTS);
        assert!(cache.evict_before(10 + MAX_CACHED_ATTACHMENTS as u64));
        assert!(cache.is_empty());
    }
}
