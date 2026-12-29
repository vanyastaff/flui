//! The bind groups a `Scene3d` draws with, kept across frames (ADR-0434).
//!
//! Every group a scene binds names only resources that outlive a frame: the
//! frame buffer, the shadow map or its stand-in, material textures, the
//! samplers and the WBOIT attachments. Each group is created on the replaying
//! thread the first time its resources meet and reused while they stay the
//! same, so a warm frame of an unchanged scene creates none. A group is keyed
//! by every resource it names: a replaced buffer, view or attachment misses
//! and creates a new group.

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::pipelines::Scene3dPipelines;

/// Frames a material group may stay unused before it is dropped.
const MAX_IDLE_FRAMES: u64 = 60;
/// Material groups kept past a frame that used more: beyond it, a frame's
/// end drops every group that frame did not bind.
const MAX_CACHED_MATERIALS: usize = 256;

/// The views a material binds; instances that bind the same views and image
/// range share one bind group, and their batches one material index.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct MaterialBinding {
    pub(super) base: wgpu::TextureView,
    pub(super) range: crate::resources::image_range::ImageRangeBinding,
    pub(super) metallic_roughness: wgpu::TextureView,
    pub(super) normal: wgpu::TextureView,
}

/// How many times longer than wide a pixel of a face may be on its texture and still be read at the
/// level of its width. A device without anisotropic reads takes the level of its length.
const MATERIAL_ANISOTROPY: u16 = 8;

/// The samplers of the scenes' groups, which live as long as the painter.
pub(super) struct SceneSamplers {
    /// Compares against the shadow map.
    shadow: wgpu::Sampler,
    /// Trilinear, repeating and anisotropic: a material's textures, on faces that turn from the
    /// camera.
    material: wgpu::Sampler,
    /// Bilinear and clamped to the edge: the DFG table.
    dfg: wgpu::Sampler,
}

impl SceneSamplers {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        Self {
            shadow: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("FLUI Scene3d Shadow Comparison Sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                compare: Some(wgpu::CompareFunction::LessEqual),
                ..Default::default()
            }),
            material: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("FLUI Scene3d Trilinear Repeat Sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: MATERIAL_ANISOTROPY,
                ..Default::default()
            }),
            dfg: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("FLUI Scene3d Bilinear Clamp Sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }
}

/// What a group is made with beside the resources it names: fixed for the life
/// of the painter's pipeline set and resources.
#[derive(Clone, Copy)]
pub(super) struct GroupLayouts<'a> {
    pub(super) pipelines: &'a Scene3dPipelines,
    pub(super) samplers: &'a SceneSamplers,
}

struct CachedMaterial {
    group: wgpu::BindGroup,
    last_used_frame: u64,
}

/// The bind groups of a painter's 3D scenes, owned by `Scene3dResources`.
#[derive(Default)]
pub(super) struct BindGroupCache {
    /// The shadow pass's group over the frame buffer.
    shadow: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The PBR scene group over the frame buffer and a shadow view: at most
    /// one per shadow view a scene binds (the shadow map and its stand-in).
    scene: SmallVec<[(wgpu::Buffer, wgpu::TextureView, wgpu::BindGroup); 2]>,
    materials: FxHashMap<MaterialBinding, CachedMaterial>,
    /// The WBOIT resolve group over the accumulation and weight views.
    wboit_resolve: Option<(wgpu::TextureView, wgpu::TextureView, wgpu::BindGroup)>,
    /// Bind groups created, for the tests that hold a warm frame at none.
    created: u64,
    pending_creations: u64,
}

impl BindGroupCache {
    fn create(
        &mut self,
        device: &wgpu::Device,
        desc: &wgpu::BindGroupDescriptor<'_>,
    ) -> wgpu::BindGroup {
        self.created = self.created.saturating_add(1);
        self.pending_creations = self.pending_creations.saturating_add(1);
        device.create_bind_group(desc)
    }

    pub(super) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.pending_creations)
    }

    /// The shadow pass's group: the first `SHADOW_UNIFORMS_SIZE` bytes of a
    /// region of `buffer`, at a dynamic offset.
    pub(super) fn shadow(
        &mut self,
        device: &wgpu::Device,
        layouts: &GroupLayouts<'_>,
        buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        if let Some((cached, group)) = &self.shadow
            && cached == buffer
        {
            return group.clone();
        }
        let group = self.create(
            device,
            &wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d Shadow BG"),
                layout: &layouts.pipelines.shadow.group,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: region_binding(buffer, super::uniforms::SHADOW_UNIFORMS_SIZE),
                }],
            },
        );
        self.shadow = Some((buffer.clone(), group.clone()));
        group
    }

    /// The PBR scene group: a region's scene uniforms at a dynamic offset,
    /// the shadow view and its comparison sampler, and the DFG table, which
    /// lives as long as the resources and so is no part of the key.
    pub(super) fn scene(
        &mut self,
        device: &wgpu::Device,
        layouts: &GroupLayouts<'_>,
        buffer: &wgpu::Buffer,
        shadow_view: &wgpu::TextureView,
        dfg: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        if let Some((_, _, group)) = self
            .scene
            .iter()
            .find(|(cached, view, _)| cached == buffer && view == shadow_view)
        {
            return group.clone();
        }
        let group = self.create(
            device,
            &wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d Scene BG"),
                layout: &layouts.pipelines.meshes.scene_group,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: region_binding(
                            buffer,
                            std::mem::size_of::<super::uniforms::Scene3dUniforms>() as u64,
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(shadow_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&layouts.samplers.shadow),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(dfg),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&layouts.samplers.dfg),
                    },
                ],
            },
        );
        // A group over a replaced buffer is never bound again, and would
        // hold that buffer alive; a third shadow view replaces the oldest
        // entry. Every scene asks for its scene group, so no group outlives
        // the frame its buffer was replaced in.
        self.scene.retain(|(cached, _, _)| cached == buffer);
        if self
            .shadow
            .as_ref()
            .is_some_and(|(cached, _)| cached != buffer)
        {
            self.shadow = None;
        }
        if self.scene.len() >= 2 {
            self.scene.remove(0);
        }
        self.scene
            .push((buffer.clone(), shadow_view.clone(), group.clone()));
        group
    }

    /// The group of `material`'s three views and the material sampler,
    /// marked used in `frame`.
    pub(super) fn material(
        &mut self,
        device: &wgpu::Device,
        layouts: &GroupLayouts<'_>,
        material: &MaterialBinding,
        frame: u64,
    ) -> wgpu::BindGroup {
        if let Some(cached) = self.materials.get_mut(material) {
            cached.last_used_frame = frame;
            return cached.group.clone();
        }
        let [range_map, range_params] = material.range.entries();
        let group = self.create(
            device,
            &wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d Material BG"),
                layout: &layouts.pipelines.meshes.material_group,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(&layouts.samplers.material),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&material.base),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&material.metallic_roughness),
                    },
                    range_map,
                    range_params,
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(&material.normal),
                    },
                ],
            },
        );
        self.materials.insert(
            material.clone(),
            CachedMaterial {
                group: group.clone(),
                last_used_frame: frame,
            },
        );
        group
    }

    /// The WBOIT resolve group over the accumulation and weight views.
    pub(super) fn wboit_resolve(
        &mut self,
        device: &wgpu::Device,
        layouts: &GroupLayouts<'_>,
        [accum, weight]: [&wgpu::TextureView; 2],
    ) -> wgpu::BindGroup {
        if let Some((cached_accum, cached_weight, group)) = &self.wboit_resolve
            && cached_accum == accum
            && cached_weight == weight
        {
            return group.clone();
        }
        let group = self.create(
            device,
            &wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d WBOIT Resolve BG"),
                layout: &layouts.pipelines.composite.group,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(accum),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(weight),
                    },
                ],
            },
        );
        self.wboit_resolve = Some((accum.clone(), weight.clone(), group.clone()));
        group
    }

    /// Drops the material groups idle past `MAX_IDLE_FRAMES` at the end of
    /// `frame`, and every group `frame` did not bind while more than
    /// `MAX_CACHED_MATERIALS` remain. A material group holds its textures
    /// alive, so the bound is on memory as much as on entries.
    pub(super) fn end_frame(&mut self, frame: u64) {
        self.materials
            .retain(|_, cached| frame.saturating_sub(cached.last_used_frame) <= MAX_IDLE_FRAMES);
        if self.materials.len() > MAX_CACHED_MATERIALS {
            self.materials
                .retain(|_, cached| cached.last_used_frame >= frame);
        }
    }

    /// Drops the scene groups, so a shadow map evicted as idle is freed.
    pub(super) fn forget_scene_groups(&mut self) {
        self.scene.clear();
    }

    /// Drops the WBOIT resolve group, so evicted WBOIT targets are freed.
    pub(super) fn forget_wboit_resolve(&mut self) {
        self.wboit_resolve = None;
    }

    /// Drops every group, and the resources only they still hold.
    pub(super) fn clear(&mut self) {
        let created = self.created;
        let pending_creations = self.pending_creations;
        *self = Self {
            created,
            pending_creations,
            ..Self::default()
        };
    }

    #[cfg(feature = "testing")]
    pub(super) fn created(&self) -> u64 {
        self.created
    }

    /// Whether the shadow group is kept, the scene groups kept, and whether
    /// the WBOIT resolve group is.
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn held_groups(&self) -> (bool, usize, bool) {
        (
            self.shadow.is_some(),
            self.scene.len(),
            self.wboit_resolve.is_some(),
        )
    }
}

/// `size` bytes at the start of a region of `buffer`, bound at a dynamic
/// offset the draw passes.
fn region_binding(buffer: &wgpu::Buffer, size: u64) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer,
        offset: 0,
        size: std::num::NonZeroU64::new(size),
    })
}
