//! Lazy, bounded 3D GPU mesh cache, fallback material textures, shadow
//! atlases, and the reclamation of what no scene used of late.
//!
//! The meshes and environment maps are cache-class holders of the memory ledger (ADR-0461), the
//! kept targets and the shadow atlases a transient one, which the ledger's one
//! order evicts and which go after 60 draws unused.

use std::num::NonZeroU64;

use flui_foundation::MemoryHolderKind;
use flui_painting::scene3d::{EnvironmentMap, Mesh3d};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

use crate::device::samples::Samples;
use crate::resources::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder,
};

use super::{
    DEPTH_FORMAT, WBOIT_ACCUM_FORMAT, WBOIT_WEIGHT_FORMAT, bent::DrawnMesh,
    bindings::SceneSamplers, kept_targets::KeptTargets, shadow_atlas::ShadowAtlases,
    shadows::ShadowPlan, uniforms::GpuVertex3d,
};

/// Maximum cached `Mesh3d` GPU vertex/index buffer pairs retained.
const MAX_CACHED_MESHES: usize = 256;
/// Draws a kept target or a shadow atlas can stay unused before the memory pass
/// evicts it.
const MAX_ATTACHMENT_IDLE_FRAMES: u64 = 60;

pub(super) struct CachedGpuMesh {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    /// The triangles with their corners the other way around, for the instances that mirror the mesh. A pipeline
    /// takes the front of a triangle by the way its corners go around, so these need none of their own.
    pub(super) mirrored_index_buffer: Option<wgpu::Buffer>,
    pub(super) index_count: u32,
    pub(super) byte_size: usize,
    pub(super) last_used_frame: u64,
}

/// What a scene binds in place of a texture it lacks, and the DFG table. A view
/// keeps its texture.
#[derive(Clone)]
pub(super) struct FallbackTextures {
    pub(super) white: wgpu::TextureView,
    pub(super) metallic_roughness: wgpu::TextureView,
    pub(super) flat_normal: wgpu::TextureView,
    /// The map of a scene in which no light casts.
    pub(super) no_shadow: wgpu::TextureView,
    /// The surroundings of a scene whose light has no map.
    pub(super) no_environment: wgpu::TextureView,
    /// The split-sum DFG table (ADR-0435 §3), uploaded once with these.
    pub(super) dfg: wgpu::TextureView,
}

/// Persistent 3D mesh buffer cache, lazy fallback PBR textures, lazy shadow
/// atlases, the targets a later pass of a scene reads, and warm-frame scratch
/// vectors owned by [`crate::resources::GpuResources`].
pub(crate) struct Scene3dResources {
    pub(super) meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    /// Current-frame overflow meshes when a single frame exceeds `MAX_CACHED_MESHES`,
    /// keeping persistent `meshes` within cap while never dropping draws in the
    /// active frame.
    pub(super) frame_overflow_meshes: FxHashMap<NonZeroU64, CachedGpuMesh>,
    total_mesh_bytes: usize,
    /// The environment maps scenes reflect (ADR-0569).
    pub(super) environments: super::environments::EnvironmentMaps,
    /// The ledger's draw tick now being drawn.
    pub(super) current_frame: u64,
    /// The meshes and the shadow atlases dropped since the last report, which
    /// work already submitted may still read; the kept targets count
    /// their own.
    dropped: DroppedBytes,
    fallbacks: Option<FallbackTextures>,
    /// What the lights of the scenes draw their shadows into.
    shadow_atlases: ShadowAtlases,
    /// Scratch: the shadows of the scene being prepared.
    pub(super) shadows: ShadowPlan,
    pub(super) samplers: SceneSamplers,
    /// What a later pass of a scene reads.
    pub(super) kept_targets: KeptTargets,
    /// Prepared recordings handed back after they were encoded, so their
    /// vectors keep their capacity across frames.
    pub(super) spare_recordings: Vec<super::recording::Scene3dRecording>,
    /// Live surfaces a prepared recording samples, kept out of the pool until
    /// that recording is ordered in the frame (ADR-0432).
    pub(crate) held_live: Vec<crate::resources::texture_pool::PooledTexture>,
    /// Scratch: the instances of the scene being prepared.
    pub(super) instances: super::instances::SceneInstances,
    /// The buffer every scene of a frame writes its region into (ADR-0434).
    pub(super) frame_data: super::frame_data::FrameData,
    pub(super) bent: super::bent::BentVertices,
    /// The bind groups scenes draw with, kept across frames (ADR-0434).
    pub(super) bind_groups: super::bindings::BindGroupCache,
    /// The worker that records prepared scenes beside the replay (ADR-0432).
    pub(super) encode_worker:
        crate::device::encode_worker::EncodeWorker<super::recording::Scene3dRecording>,
    /// Whether a top-level scene is prepared ahead of the walk and recorded
    /// on the encode worker; off, every scene records in place.
    pub(super) parallel_encoding: bool,
    pub(super) cards: super::card_batches::SceneCards,
    pub(super) live_textures: Vec<Option<crate::resources::texture_pool::PooledTexture>>,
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
    /// fallback textures and shadow atlases are created lazily on first 3D draw.
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            meshes: FxHashMap::default(),
            frame_overflow_meshes: FxHashMap::default(),
            total_mesh_bytes: 0,
            environments: super::environments::EnvironmentMaps::default(),
            current_frame: 0,
            dropped: DroppedBytes::default(),
            fallbacks: None,
            shadow_atlases: ShadowAtlases::default(),
            shadows: ShadowPlan::default(),
            samplers: SceneSamplers::new(device),
            kept_targets: KeptTargets::default(),
            spare_recordings: Vec::new(),
            held_live: Vec::new(),
            instances: super::instances::SceneInstances::default(),
            frame_data: super::frame_data::FrameData::default(),
            bent: super::bent::BentVertices::default(),
            bind_groups: super::bindings::BindGroupCache::default(),
            encode_worker: crate::device::encode_worker::EncodeWorker::default(),
            parallel_encoding: true,
            cards: super::card_batches::SceneCards::default(),
            live_textures: Vec::new(),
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
            .saturating_add(self.kept_targets.take_creations())
            .saturating_add(self.environments.take_creations())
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

    /// Drops the attachments and the shadow atlases last used before `before`,
    /// and the kept groups that name one, which would hold it alive; answers the
    /// bytes dropped.
    fn evict_attachments(&mut self, before: u64) -> u64 {
        let held = self.attachment_bytes();
        if self.kept_targets.evict_before(before) {
            self.bind_groups.forget_wboit_resolve();
        }
        let shadows = self.shadow_atlases.evict_before(before);
        if shadows > 0 {
            self.bind_groups.forget_scene_groups();
            self.dropped.add(MemoryClass::Transient, shadows);
        }
        held - self.attachment_bytes()
    }

    /// The oldest use of a mesh and of an environment map.
    fn oldest_cached(&self) -> (Option<u64>, Option<u64>) {
        let mesh = self
            .meshes
            .values()
            .map(|entry| entry.last_used_frame)
            .min();
        (mesh, self.environments.oldest())
    }

    /// Drops the meshes and environment maps last used before `before`, the oldest
    /// first, until `need` bytes are gone; answers the bytes dropped. A map takes the
    /// kept groups that may name it along, which would hold it alive.
    fn evict_cached(&mut self, before: u64, need: u64) -> u64 {
        let mut freed = 0u64;
        while freed < need {
            let (mesh, map) = self.oldest_cached();
            let Some(oldest) = mesh.into_iter().chain(map).min().filter(|&at| at < before) else {
                break;
            };
            freed = freed.saturating_add(if map == Some(oldest) {
                self.bind_groups.forget_scene_groups();
                self.environments.drop_oldest()
            } else {
                self.drop_oldest_mesh()
            });
        }
        if self.meshes.is_empty() {
            self.meshes.shrink_to_fit();
        }
        freed
    }

    /// Drops the least recently used mesh; answers its bytes, zero where there is none.
    fn drop_oldest_mesh(&mut self) -> u64 {
        let oldest = self
            .meshes
            .iter()
            .min_by_key(|(_, entry)| entry.last_used_frame)
            .map(|(id, _)| *id);
        let Some(evicted) = oldest.and_then(|id| self.meshes.remove(&id)) else {
            return 0;
        };
        self.total_mesh_bytes = self.total_mesh_bytes.saturating_sub(evicted.byte_size);
        let bytes = evicted.byte_size as u64;
        self.dropped.add(MemoryClass::Cache, bytes);
        bytes
    }

    /// The bytes of the attachments and the shadow atlases.
    fn attachment_bytes(&self) -> u64 {
        let shadow = self.shadow_atlases.bytes();
        self.kept_targets.bytes().saturating_add(shadow)
    }

    /// The draw count of the least recently used attachment or shadow atlas.
    fn oldest_attachment(&self) -> Option<u64> {
        let shadow = self.shadow_atlases.oldest();
        self.kept_targets.oldest().into_iter().chain(shadow).min()
    }

    /// Lets go of what a scene keeps between frames beyond its charged bytes:
    /// the bind groups, the frame buffer's room, the fallback textures and the
    /// scratch vectors. Called under critical memory pressure, between frames.
    pub(crate) fn release_scratch(&mut self) {
        self.frame_overflow_meshes.clear();
        self.bind_groups.clear();
        self.frame_data.reclaim();
        self.bent = super::bent::BentVertices::default();
        self.fallbacks = None;
        self.spare_recordings = Vec::new();
        self.instances = super::instances::SceneInstances::default();
        self.cards = super::card_batches::SceneCards::default();
        self.live_textures = Vec::new();
        self.rendered_cards = Vec::new();
    }

    pub(super) fn ensure_fallbacks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> &FallbackTextures {
        let creations = &mut self.texture_creations;
        self.fallbacks.get_or_insert_with(|| {
            *creations = creations.saturating_add(6);
            let make_1x1 = |label: &'static str, px: [u8; 4]| -> wgpu::TextureView {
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
                tex.create_view(&wgpu::TextureViewDescriptor::default())
            };

            let white = make_1x1("FLUI 3D Fallback White", [255, 255, 255, 255]);
            let metallic_roughness = make_1x1("FLUI 3D Fallback MR", [0, 255, 255, 255]);
            let flat_normal = make_1x1("FLUI 3D Fallback Normal", [128, 128, 255, 255]);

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
            let no_shadow = dummy_shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let dfg_tex = super::dfg::create_dfg_texture(device, queue);
            let dfg = dfg_tex.create_view(&wgpu::TextureViewDescriptor::default());

            FallbackTextures {
                white,
                metallic_roughness,
                flat_normal,
                no_shadow,
                no_environment: super::environments::black(device, queue),
                dfg,
            }
        })
    }

    /// The shadow atlas of `size`, used in this frame.
    pub(super) fn ensure_shadow_atlas(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
    ) -> wgpu::TextureView {
        let (view, created) = (self.shadow_atlases).ensure(device, size, self.current_frame);
        self.texture_creations += u64::from(created);
        view
    }

    /// The cube of `map`, used in this frame.
    pub(super) fn ensure_environment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &EnvironmentMap,
    ) -> wgpu::TextureView {
        self.environments
            .ensure(device, queue, map, self.current_frame)
    }

    /// The mesh of `id`, resident this frame.
    fn mesh(&self, id: &NonZeroU64) -> Option<&CachedGpuMesh> {
        (self.meshes.get(id)).or_else(|| self.frame_overflow_meshes.get(id))
    }

    /// Whether what `drawn` draws is resident this frame.
    pub(super) fn has_mesh(&self, drawn: DrawnMesh) -> bool {
        self.mesh(&drawn.mesh).is_some() && self.bent.holds(drawn)
    }

    /// The buffers of what a resident `drawn` draws, cloned for a recording.
    pub(super) fn mesh_buffers(&self, drawn: DrawnMesh) -> Option<super::recording::MeshBuffers> {
        let mesh = self.mesh(&drawn.mesh)?;
        let index = if drawn.is_mirrored {
            mesh.mirrored_index_buffer.as_ref()?
        } else {
            &mesh.index_buffer
        };
        let (vertex, vertices) = match drawn.bent {
            Some(instance) => self.bent.of(instance)?,
            None => (mesh.vertex_buffer.clone(), 0..mesh.vertex_buffer.size()),
        };
        Some(super::recording::MeshBuffers {
            vertex,
            vertices,
            index: index.clone(),
            index_count: mesh.index_count,
        })
    }

    /// Has the buffers of `mesh` for this frame, those of its mirrored triangles too where an instance
    /// `is_mirrored`.
    pub(super) fn ensure_mesh(&mut self, device: &wgpu::Device, mesh: &Mesh3d, is_mirrored: bool) {
        self.ensure_buffers(device, mesh);
        if !is_mirrored {
            return;
        }
        let (held, is_cached) = match self.meshes.get_mut(&mesh.id()) {
            Some(held) => (Some(held), true),
            None => (self.frame_overflow_meshes.get_mut(&mesh.id()), false),
        };
        let held = held.expect("BUG: a mesh has buffers once they are asked for");
        if held.mirrored_index_buffer.is_none() {
            let mirrored: Vec<[u32; 3]> = (mesh.indices().as_chunks().0.iter())
                .map(|&[a, b, c]| [a, c, b])
                .collect();
            let contents = bytemuck::cast_slice(&mirrored);
            held.mirrored_index_buffer = Some(device.create_buffer_init(
                &wgpu::util::BufferInitDescriptor {
                    label: Some("FLUI Mesh3d Mirrored Index Buffer"),
                    contents,
                    usage: wgpu::BufferUsages::INDEX,
                },
            ));
            held.byte_size = held.byte_size.saturating_add(contents.len());
            if is_cached {
                self.total_mesh_bytes = self.total_mesh_bytes.saturating_add(contents.len());
            }
        }
    }

    fn ensure_buffers(&mut self, device: &wgpu::Device, mesh: &Mesh3d) {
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

        let gpu_verts: Vec<_> = GpuVertex3d::all(mesh, mesh.vertices().iter().copied()).collect();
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
            mirrored_index_buffer: None,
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

    /// A target of `px` a later pass of the scene reads. One let go for it goes
    /// with the composite's group, which holds the targets it samples alive.
    fn kept_target(
        &mut self,
        device: &wgpu::Device,
        px: (u32, u32),
        format: wgpu::TextureFormat,
        samples: Samples,
    ) -> wgpu::TextureView {
        let frame = self.current_frame;
        let taken = self.kept_targets.take(device, px, format, samples, frame);
        if taken.pushed_out {
            self.bind_groups.forget_wboit_resolve();
        }
        taken.view
    }

    /// The depth of `px` at `samples` that outlives the pass writing it.
    pub(super) fn kept_depth(
        &mut self,
        device: &wgpu::Device,
        px: (u32, u32),
        samples: Samples,
    ) -> wgpu::TextureView {
        self.kept_target(device, px, DEPTH_FORMAT, samples)
    }

    /// The accumulation and weight targets of `px` the composite samples.
    pub(super) fn wboit_targets(
        &mut self,
        device: &wgpu::Device,
        px: (u32, u32),
    ) -> [wgpu::TextureView; 2] {
        [WBOIT_ACCUM_FORMAT, WBOIT_WEIGHT_FORMAT]
            .map(|format| self.kept_target(device, px, format, Samples::One))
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
        attachments.add(MemoryClass::Transient, self.kept_targets.take_dropped());
        let mut meshes = DroppedBytes::default();
        std::mem::swap(&mut meshes, &mut self.dropped);
        // The shadow atlases are attachments; the meshes the only cache bytes.
        let shadow = meshes.take(MemoryClass::Transient);
        attachments.add(MemoryClass::Transient, shadow);
        report.dropped(MemoryHolderKind::SceneAttachments, &mut attachments);
        report.dropped(MemoryHolderKind::SceneMeshes, &mut meshes);
        let environments = &mut self.environments;
        report.held(
            MemoryHolderKind::SceneEnvironments,
            MemoryClass::Cache,
            environments.bytes(),
        );
        report.dropped(
            MemoryHolderKind::SceneEnvironments,
            &mut environments.dropped,
        );
    }

    fn begin_draw(&mut self, now: DrawTick) {
        if now.count() == self.current_frame {
            return;
        }
        self.frame_overflow_meshes.clear();
        // The draw that ends is the one material groups were marked in.
        self.bind_groups.end_frame(self.current_frame);
        self.frame_data.end_frame();
        self.bent.end_frame();
        self.current_frame = now.count();
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        let oldest = match class {
            MemoryClass::Transient => self.oldest_attachment()?,
            MemoryClass::Cache => {
                let (mesh, map) = self.oldest_cached();
                mesh.into_iter().chain(map).min()?
            }
            _ => return None,
        };
        let oldest = DrawTick::from_count(oldest);
        (oldest < now).then_some(oldest)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        let bytes = match class {
            MemoryClass::Transient => self.evict_attachments(before.count()),
            MemoryClass::Cache => self.evict_cached(before.count(), need),
            _ => return EvictionResult::default(),
        };
        EvictionResult { bytes }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Transient).then_some(MAX_ATTACHMENT_IDLE_FRAMES)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::{super::bindings::SceneBinding, *};

    /// WBOIT targets pushed out by a full set, and targets and a shadow atlas evicted
    /// as idle, take the kept groups over them along, so nothing holds a dropped
    /// texture alive.
    ///
    /// Red-check: drop the `forget_wboit_resolve` call from `evict_attachments`
    /// and a group outlives the target it names.
    /// ```diff
    /// src/replay/scene3d/resources.rs
    ///  if self.kept_targets.evict_before(before) {
    /// -    self.bind_groups.forget_wboit_resolve();
    /// ```
    /// Or drop its `forget_scene_groups` call.
    /// ```diff
    /// src/replay/scene3d/resources.rs
    ///  if shadows > 0 {
    /// -    self.bind_groups.forget_scene_groups();
    /// ```
    /// Or drop the `forget_wboit_resolve` call of `kept_target`.
    /// ```diff
    /// src/replay/scene3d/resources.rs
    ///  if taken.pushed_out {
    /// -    self.bind_groups.forget_wboit_resolve();
    /// ```
    #[test]
    fn a_dropped_shadow_atlas_or_wboit_target_drops_the_groups_over_it() {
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
        let shadow_view = resources.ensure_shadow_atlas(&device, (1024, 1024));
        let fallbacks = resources.ensure_fallbacks(&device, &queue).clone();
        let binding = |buffer: &wgpu::Buffer| SceneBinding {
            buffer: buffer.clone(),
            shadow: shadow_view.clone(),
            environment: fallbacks.no_environment.clone(),
        };
        let dfg = &fallbacks.dfg;
        let region = resources.frame_data.write(
            &device,
            &queue,
            &[0; super::super::uniforms::SCENE_UNIFORMS_STRIDE as usize],
        );
        let layouts = super::super::bindings::GroupLayouts {
            pipelines: &pipelines,
            samplers: &resources.samplers,
        };
        let _ = resources
            .bind_groups
            .scene(&device, &layouts, &binding(&region.buffer), dfg, 0);
        let composite = |resources: &mut Scene3dResources| {
            let [accum, weight] = resources.wboit_targets(&device, (4, 4));
            let layouts = super::super::bindings::GroupLayouts {
                pipelines: &pipelines,
                samplers: &resources.samplers,
            };
            let _ = resources
                .bind_groups
                .wboit_resolve(&device, &layouts, [&accum, &weight]);
        };
        composite(&mut resources);
        assert_eq!(resources.bind_groups.held_groups(), (false, 1, true));

        for size in 1..=super::super::kept_targets::KEPT_TARGETS as u32 {
            let _ = resources.kept_depth(&device, (size, 8), Samples::One);
        }
        assert_eq!(
            resources.bind_groups.held_groups(),
            (false, 1, false),
            "no kept group names a target pushed out"
        );
        composite(&mut resources);
        assert_eq!(resources.bind_groups.held_groups(), (false, 1, true));

        // The groups go with the textures: an idle release reads no ledger.
        let mut ledger = crate::resources::memory::MemoryLedger::default();
        for _ in 0..=MAX_ATTACHMENT_IDLE_FRAMES {
            ledger.advance_tick();
            resources.begin_draw(ledger.tick());
            let _ = crate::resources::memory::evict_aged(&ledger, &mut [&mut resources]);
        }
        assert!(resources.shadow_atlases.bytes() == 0 && resources.kept_targets.is_empty());
        assert_eq!(
            resources.bind_groups.held_groups(),
            (false, 0, false),
            "no kept group names an evicted texture"
        );
        let _ = ledger.measure(&mut [&mut resources]);
        let done = crate::device::domain::SubmissionSerial::default();
        ledger.sweep(done, done);
        assert_eq!(ledger.measure(&mut [&mut resources]).transient, 0);
    }

    /// The ledger's order drops the environment map unused the longest, its bytes and the kept
    /// group that names it, and leaves the one drawn since; a map drawn again is uploaded once.
    ///
    /// Red-check: drop `forget_scene_groups` from `evict_cached` and a group
    /// outlives the map it names.
    /// ```diff
    /// src/replay/scene3d/resources.rs
    /// -                self.bind_groups.forget_scene_groups();
    ///  self.environments.drop_oldest()
    /// ```
    /// Answer the newest map from `drop_oldest` and the wrong one goes.
    /// ```diff
    /// src/replay/scene3d/environments.rs
    /// -            .min_by_key(|(_, map)| map.last_used_frame)
    /// +            .max_by_key(|(_, map)| map.last_used_frame)
    /// ```
    #[test]
    fn the_environment_map_unused_the_longest_is_evicted_with_its_group() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("Scene3d environment eviction")
        else {
            return;
        };
        let mut resources = Scene3dResources::new(&device);
        let pipelines = crate::replay::scene3d::Scene3dPipelines::try_new(
            crate::device::pipeline_device::PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("the test device draws 3D");
        let map = |level: u8| {
            let pixel = flui_painting::paint::Image::from_rgba8(1, 1, vec![level, 0, 0, 255]);
            EnvironmentMap::try_from_equirect(&pixel).expect("a pixel is a panorama")
        };
        let (old, new) = (map(1), map(2));
        let bytes = 4 * old.texels().len() as u64;
        let mut ledger = crate::resources::memory::MemoryLedger::default();

        ledger.advance_tick();
        resources.begin_draw(ledger.tick());
        let shadow = resources.ensure_shadow_atlas(&device, (1024, 1024));
        let dfg = resources.ensure_fallbacks(&device, &queue).dfg.clone();
        let environment = resources.ensure_environment(&device, &queue, &old);
        let region = resources.frame_data.write(&device, &queue, &[0; 2048]);
        let binding = SceneBinding {
            buffer: region.buffer,
            shadow,
            environment,
        };
        let layouts = super::super::bindings::GroupLayouts {
            pipelines: &pipelines,
            samplers: &resources.samplers,
        };
        let _ = resources
            .bind_groups
            .scene(&device, &layouts, &binding, &dfg, 1);

        ledger.advance_tick();
        resources.begin_draw(ledger.tick());
        let kept = resources.ensure_environment(&device, &queue, &new);
        let _ = resources.take_texture_creations();
        assert_eq!(resources.environments.bytes(), 2 * bytes);

        let freed = resources.evict_oldest(MemoryClass::Cache, ledger.tick(), u64::MAX);
        assert_eq!(freed.bytes, bytes, "the map this draw uses stays");
        assert_eq!(resources.environments.bytes(), bytes);
        assert_eq!(resources.bind_groups.held_groups(), (false, 0, false));
        assert_eq!(resources.ensure_environment(&device, &queue, &new), kept);
        assert_eq!(resources.take_texture_creations(), 0);
        let _ = resources.ensure_environment(&device, &queue, &old);
        assert_eq!(resources.take_texture_creations(), 1);
    }

    /// A frame buffer replaced by a larger one takes the kept groups over
    /// the old one along at the next scene, the shadow group included, so
    /// the old buffer is freed once the frame that used it has run.
    ///
    /// Red-check: drop the shadow group's buffer check from
    /// `BindGroupCache::scene` and the shadow group keeps the old buffer.
    /// ```diff
    /// src/replay/scene3d/bindings.rs
    /// -        if self
    /// -            .shadow
    /// -            .as_ref()
    /// -            .is_some_and(|(cached, _)| cached != buffer)
    /// -        {
    /// -            self.shadow = None;
    /// -        }
    /// ```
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
        let shadow_view = resources.ensure_shadow_atlas(&device, (1024, 1024));
        let fallbacks = resources.ensure_fallbacks(&device, &queue).clone();
        let binding = |buffer: &wgpu::Buffer| SceneBinding {
            buffer: buffer.clone(),
            shadow: shadow_view.clone(),
            environment: fallbacks.no_environment.clone(),
        };
        let dfg = &fallbacks.dfg;
        let layouts = super::super::bindings::GroupLayouts {
            pipelines: &pipelines,
            samplers: &resources.samplers,
        };
        let first = resources.frame_data.write(
            &device,
            &queue,
            &[0; super::super::uniforms::SCENE_UNIFORMS_STRIDE as usize],
        );
        let _ = resources
            .bind_groups
            .shadow(&device, &layouts, &first.buffer);
        let _ = resources
            .bind_groups
            .scene(&device, &layouts, &binding(&first.buffer), dfg, 0);
        assert_eq!(resources.bind_groups.held_groups(), (true, 1, false));

        // Larger than the first buffer: the region takes a new one.
        let second = resources
            .frame_data
            .write(&device, &queue, &vec![0; 128 * 1024]);
        assert_ne!(
            first.buffer, second.buffer,
            "the region replaced the buffer"
        );
        let _ = resources
            .bind_groups
            .scene(&device, &layouts, &binding(&second.buffer), dfg, 0);
        assert_eq!(
            resources.bind_groups.held_groups(),
            (false, 1, false),
            "only the new buffer's scene group is kept"
        );
    }

    /// The triangles of a mirrored mesh are made once, where an instance mirrors it, and count for the memory
    /// of the mesh until it goes.
    ///
    /// Red-check: they are not counted
    /// ```diff
    /// src/replay/scene3d/resources.rs
    /// -                self.total_mesh_bytes = self.total_mesh_bytes.saturating_add(contents.len());
    /// ```
    #[test]
    fn the_triangles_of_a_mirrored_mesh_count_for_its_memory() {
        let (device, _) = crate::tests::support::noop_device_and_queue();
        let mut resources = Scene3dResources::new(&device);
        let mesh = Mesh3d::cube(1.0);
        resources.ensure_mesh(&device, &mesh, false);
        let plain = resources.total_mesh_bytes;
        for _ in 0..2 {
            resources.ensure_mesh(&device, &mesh, true);
            let mirrored = size_of_val(mesh.indices());
            assert_eq!(resources.total_mesh_bytes, plain + mirrored);
        }
        let held = &resources.meshes[&mesh.id()];
        assert_eq!(held.byte_size, resources.total_mesh_bytes);
    }
}
