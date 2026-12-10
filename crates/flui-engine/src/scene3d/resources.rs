//! Lazy, bounded 3D GPU mesh cache, fallback material textures, shadow-map
//! target, and frame-idle attachment reclamation.

use std::num::NonZeroU64;

use flui_foundation::memory::MemoryPressureLevel;
use flui_painting::scene3d::{Mesh3d, Vertex3d};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

use crate::graph::RenderGraph;

use super::{DEPTH_FORMAT, SHADOW_MAP_SIZE, uniforms::GpuVertex3d};

/// Maximum cached `Mesh3d` GPU vertex/index buffer pairs retained.
const MAX_CACHED_MESHES: usize = 256;
/// Maximum GPU byte budget for cached `Mesh3d` buffers (64 MiB).
const MAX_MESH_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Frames an MSAA / depth / WBOIT attachment can stay unused before reclamation.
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

pub(super) struct CachedAttachment {
    key: AttachmentKey,
    _texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    last_used_frame: u64,
}

pub(super) struct FallbackTextures {
    pub(super) white_view: wgpu::TextureView,
    pub(super) default_mr_view: wgpu::TextureView,
    pub(super) flat_normal_view: wgpu::TextureView,
    pub(super) dummy_shadow_view: wgpu::TextureView,
    _textures: [wgpu::Texture; 4],
}

pub(super) struct MaterialViews {
    pub(super) base: Option<wgpu::TextureView>,
    pub(super) is_live_premul: bool,
    pub(super) metallic_roughness: Option<wgpu::TextureView>,
    pub(super) normal: Option<wgpu::TextureView>,
}

/// Persistent 3D mesh buffer cache, lazy fallback PBR textures, lazy shadow-map
/// target, reusable MSAA / Depth / WBOIT attachments, and warm-frame scratch
/// vectors owned by [`crate::resources::GpuResources`].
pub(crate) struct Scene3dResources {
    pub(super) meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    /// Current-frame overflow meshes when a single frame exceeds `MAX_CACHED_MESHES`
    /// or `MAX_MESH_CACHE_BYTES`, keeping persistent `meshes` within cap while never
    /// dropping draws in the active frame.
    pub(super) frame_overflow_meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    total_mesh_bytes: usize,
    current_frame: u64,
    fallbacks: Option<FallbackTextures>,
    shadow_map: Option<(wgpu::Texture, wgpu::TextureView, u64)>,
    pub(super) shadow_sampler: wgpu::Sampler,
    pub(super) linear_repeat_sampler: wgpu::Sampler,
    pub(super) msaa_color: Option<CachedAttachment>,
    pub(super) depth_attachment: Option<CachedAttachment>,
    pub(super) wboit_accum: Option<CachedAttachment>,
    pub(super) wboit_reveal: Option<CachedAttachment>,
    pub(super) graph: RenderGraph,
    /// Prepared recordings handed back after they were encoded, so their
    /// vectors keep their capacity across frames.
    pub(super) spare_recordings: Vec<super::recording::Scene3dRecording>,
    /// Live surfaces a prepared recording samples, kept out of the pool until
    /// that recording is ordered in the frame (ADR-0432).
    pub(crate) held_live: Vec<crate::resources::texture_pool::PooledTexture>,
    /// Scratch: the bytes of a run of uniforms before its one queue write.
    pub(super) uniform_run: Vec<u8>,
    /// Scratch: each blended draw's squared eye distance and index.
    pub(super) blend_order: Vec<(f64, usize)>,
    /// The worker that records prepared scenes beside the replay (ADR-0432).
    pub(super) encode_worker:
        crate::frame::encode_worker::EncodeWorker<super::recording::Scene3dRecording>,
    /// Whether a top-level scene is prepared ahead of the walk and recorded
    /// on the encode worker; off, every scene records in place.
    pub(super) parallel_encoding: bool,
    pub(super) opaque_cards: Vec<(bool, wgpu::BindGroup)>,
    pub(super) wboit_cards: Vec<(bool, wgpu::BindGroup)>,
    pub(super) live_textures: Vec<Option<crate::resources::texture_pool::PooledTexture>>,
    pub(super) mat_views: Vec<MaterialViews>,
    pub(super) rendered_cards: Vec<Option<crate::resources::texture_pool::PooledTexture>>,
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

        Self {
            meshes: FxHashMap::default(),
            frame_overflow_meshes: FxHashMap::default(),
            total_mesh_bytes: 0,
            current_frame: 0,
            fallbacks: None,
            shadow_map: None,
            shadow_sampler,
            linear_repeat_sampler,
            msaa_color: None,
            depth_attachment: None,
            wboit_accum: None,
            wboit_reveal: None,
            graph: RenderGraph::default(),
            spare_recordings: Vec::new(),
            held_live: Vec::new(),
            blend_order: Vec::new(),
            uniform_run: Vec::new(),
            encode_worker: crate::frame::encode_worker::EncodeWorker::default(),
            parallel_encoding: true,
            opaque_cards: Vec::new(),
            wboit_cards: Vec::new(),
            live_textures: Vec::new(),
            mat_views: Vec::new(),
            rendered_cards: Vec::new(),
        }
    }

    #[cfg(feature = "testing")]
    pub(crate) fn set_parallel_encoding(&mut self, enabled: bool) {
        self.parallel_encoding = enabled;
    }

    #[cfg(feature = "testing")]
    pub(crate) fn worker_recordings(&self) -> u64 {
        self.encode_worker.recorded()
    }

    pub(crate) fn end_frame(&mut self) {
        self.frame_overflow_meshes.clear();
        self.current_frame = self.current_frame.saturating_add(1);
        let frame = self.current_frame;
        let evict_if_idle = |slot: &mut Option<CachedAttachment>| {
            if slot.as_ref().is_some_and(|att| {
                frame.saturating_sub(att.last_used_frame) > MAX_ATTACHMENT_IDLE_FRAMES
            }) {
                *slot = None;
            }
        };
        evict_if_idle(&mut self.msaa_color);
        evict_if_idle(&mut self.depth_attachment);
        evict_if_idle(&mut self.wboit_accum);
        evict_if_idle(&mut self.wboit_reveal);
        if self
            .shadow_map
            .as_ref()
            .is_some_and(|(_, _, used)| frame.saturating_sub(*used) > MAX_ATTACHMENT_IDLE_FRAMES)
        {
            self.shadow_map = None;
        }
    }

    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.frame_overflow_meshes.clear();
        self.msaa_color = None;
        self.depth_attachment = None;
        self.wboit_accum = None;
        self.wboit_reveal = None;
        self.shadow_map = None;
        if level == MemoryPressureLevel::Moderate {
            let cutoff = self.current_frame.saturating_sub(2);
            let mut kept_bytes = 0usize;
            self.meshes.retain(|_, entry| {
                let keep = entry.last_used_frame >= cutoff;
                if keep {
                    kept_bytes = kept_bytes.saturating_add(entry.byte_size);
                }
                keep
            });
            self.total_mesh_bytes = kept_bytes;
        } else {
            self.meshes.clear();
            self.total_mesh_bytes = 0;
            self.fallbacks = None;
            self.spare_recordings = Vec::new();
            self.blend_order = Vec::new();
            self.uniform_run = Vec::new();
            self.opaque_cards = Vec::new();
            self.wboit_cards = Vec::new();
            self.live_textures = Vec::new();
            self.mat_views = Vec::new();
            self.rendered_cards = Vec::new();
        }
    }

    pub(super) fn current_frame(&self) -> u64 {
        self.current_frame
    }

    pub(super) fn ensure_fallbacks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> &FallbackTextures {
        self.fallbacks.get_or_insert_with(|| {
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
            });
            let dummy_shadow_view =
                dummy_shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());

            FallbackTextures {
                white_view,
                default_mr_view,
                flat_normal_view,
                dummy_shadow_view,
                _textures: [white_tex, mr_tex, nrm_tex, dummy_shadow_tex],
            }
        })
    }

    pub(super) fn ensure_shadow_map(&mut self, device: &wgpu::Device) -> wgpu::TextureView {
        let frame = self.current_frame;
        let entry = self.shadow_map.get_or_insert_with(|| {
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
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view, frame)
        });
        entry.2 = frame;
        entry.1.clone()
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

        if byte_size <= MAX_MESH_CACHE_BYTES {
            while (self.meshes.len() >= MAX_CACHED_MESHES
                || self.total_mesh_bytes.saturating_add(byte_size) > MAX_MESH_CACHE_BYTES)
                && !self.meshes.is_empty()
            {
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
                }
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

        if self.meshes.len() < MAX_CACHED_MESHES
            && self.total_mesh_bytes.saturating_add(byte_size) <= MAX_MESH_CACHE_BYTES
        {
            self.total_mesh_bytes = self.total_mesh_bytes.saturating_add(byte_size);
            self.meshes.insert(mesh.id(), gpu_mesh);
        } else {
            self.frame_overflow_meshes.insert(mesh.id(), gpu_mesh);
        }
    }

    pub(super) fn ensure_attachment<'a>(
        slot: &'a mut Option<CachedAttachment>,
        device: &wgpu::Device,
        label: &'static str,
        key: AttachmentKey,
        bindable: bool,
        frame: u64,
    ) -> &'a wgpu::TextureView {
        if slot.as_ref().is_none_or(|c| c.key != key) {
            let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
            if bindable {
                usage |= wgpu::TextureUsages::TEXTURE_BINDING;
            }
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
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            *slot = Some(CachedAttachment {
                key,
                _texture: texture,
                view,
                last_used_frame: frame,
            });
        } else if let Some(att) = slot.as_mut() {
            att.last_used_frame = frame;
        }
        &slot
            .as_ref()
            .expect("BUG: CachedAttachment initialized above")
            .view
    }
}
