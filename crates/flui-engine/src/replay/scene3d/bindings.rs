//! The bind groups 3D scenes and cards draw with, kept across frames (ADR-0434).
//!
//! Every group a scene binds names only resources that outlive a frame: the
//! frame buffer, a shadow atlas or its stand-in, material textures, the
//! samplers and the WBOIT attachments. Each group is created on the replaying
//! thread the first time its resources meet and reused while they stay the
//! same, so a warm frame of an unchanged scene creates none. A group is keyed
//! by every resource it names: a replaced buffer, view or attachment misses
//! and creates a new group.

use std::{cell::OnceCell, hash::Hash};

use flui_painting::scene3d::TextureWrap;
use rustc_hash::FxHashMap;

use super::pipelines::Scene3dPipelines;

/// Frames a scene, material or card group may stay unused before it is dropped.
const MAX_IDLE_FRAMES: u64 = 60;
/// Groups of a kind kept past a frame that used more: beyond it, a frame's
/// end drops every group that frame did not bind.
const MAX_CACHED_GROUPS: usize = 256;

/// What a material binds; instances that bind the same views, sampler and image
/// range share one bind group, and their batches one material index.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct MaterialBinding {
    /// How the base colour is read, and each of the maps after it, in the order of `materials::MAPS`.
    pub(super) samplings: [MaterialSampling; 5],
    pub(super) base: wgpu::TextureView,
    pub(super) range: crate::resources::image_range::ImageRangeBinding,
    pub(super) metallic_roughness: wgpu::TextureView,
    pub(super) normal: wgpu::TextureView,
    pub(super) emissive: wgpu::TextureView,
    pub(super) occlusion: wgpu::TextureView,
}

/// The picture a card shows; the cards that show one share its group.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct CardBinding {
    pub(super) texture: wgpu::TextureView,
    pub(super) range: crate::resources::image_range::ImageRangeBinding,
}

/// What the scene group names that may change between scenes and frames.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct SceneBinding {
    pub(super) buffer: wgpu::Buffer,
    /// The shadow atlas or its stand-in.
    pub(super) shadow: wgpu::TextureView,
    /// The environment map or its stand-in.
    pub(super) environment: wgpu::TextureView,
}

/// How many times longer than wide a pixel of a face may be on its texture and still be read at the
/// level of its width. A device without anisotropic reads takes the level of its length.
const MATERIAL_ANISOTROPY: u16 = 8;

/// How the textures of a material are read: past their sides, and from near.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct MaterialSampling {
    pub(super) wrap: [TextureWrap; 2],
    pub(super) pixelated: bool,
}

impl MaterialSampling {
    /// How many there are.
    const COUNT: usize = 18;

    /// The place of this one among all of them.
    fn index(self) -> usize {
        let [along_u, along_v] = self.wrap.map(|wrap| match wrap {
            TextureWrap::Clamp => 1,
            TextureWrap::Mirror => 2,
            _ => 0,
        });
        (along_u * 3 + along_v) * 2 + usize::from(self.pixelated)
    }

    /// Trilinear, and anisotropic for faces that turn from the camera, which no device has for squares.
    fn sampler(self, device: &wgpu::Device) -> wgpu::Sampler {
        let [along_u, along_v] = self.wrap.map(|wrap| match wrap {
            TextureWrap::Clamp => wgpu::AddressMode::ClampToEdge,
            TextureWrap::Mirror => wgpu::AddressMode::MirrorRepeat,
            _ => wgpu::AddressMode::Repeat,
        });
        let (mag_filter, anisotropy_clamp) = if self.pixelated {
            (wgpu::FilterMode::Nearest, 1)
        } else {
            (wgpu::FilterMode::Linear, MATERIAL_ANISOTROPY)
        };
        device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FLUI Scene3d Material Sampler"),
            address_mode_u: along_u,
            address_mode_v: along_v,
            mag_filter,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp,
            ..Default::default()
        })
    }
}

/// The samplers of the scenes' groups, which live as long as the painter.
pub(super) struct SceneSamplers {
    /// Compares against a shadow atlas.
    shadow: wgpu::Sampler,
    /// Those of the materials seen so far, each at its [`MaterialSampling::index`].
    materials: [OnceCell<wgpu::Sampler>; MaterialSampling::COUNT],
    /// Trilinear and clamped to the edge: the DFG table and the environment map.
    clamped: wgpu::Sampler,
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
            materials: std::array::from_fn(|_| OnceCell::new()),
            clamped: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("FLUI Scene3d Trilinear Clamp Sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    fn material(&self, device: &wgpu::Device, sampling: MaterialSampling) -> &wgpu::Sampler {
        self.materials[sampling.index()].get_or_init(|| sampling.sampler(device))
    }
}

/// What a group is made with beside the resources it names: fixed for the life
/// of the painter's pipeline set and resources.
#[derive(Clone, Copy)]
pub(super) struct GroupLayouts<'a> {
    pub(super) pipelines: &'a Scene3dPipelines,
    pub(super) samplers: &'a SceneSamplers,
}

struct CachedGroup {
    group: wgpu::BindGroup,
    last_used_frame: u64,
}

/// The bind groups of a painter's 3D scenes, owned by `Scene3dResources`.
#[derive(Default)]
pub(super) struct BindGroupCache {
    /// The shadow pass's group over the frame buffer.
    shadow: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The PBR scene groups over the frame buffer, one for each shadow view and
    /// environment that scenes draw with.
    scene: FxHashMap<SceneBinding, CachedGroup>,
    materials: FxHashMap<MaterialBinding, CachedGroup>,
    cards: FxHashMap<CardBinding, CachedGroup>,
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

    /// The shadow pass's group: a view's `SHADOW_VIEW_SIZE` bytes in a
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
                    resource: region_binding(buffer, super::uniforms::SHADOW_VIEW_SIZE),
                }],
            },
        );
        self.shadow = Some((buffer.clone(), group.clone()));
        group
    }

    /// The PBR scene group: a region's scene uniforms at a dynamic offset,
    /// the shadow view and its comparison sampler, the environment map, and the
    /// DFG table, which lives as long as the resources and so is no part of the key.
    /// Marked used in `frame`.
    pub(super) fn scene(
        &mut self,
        device: &wgpu::Device,
        layouts: &GroupLayouts<'_>,
        binding: &SceneBinding,
        dfg: &wgpu::TextureView,
        frame: u64,
    ) -> wgpu::BindGroup {
        if let Some(cached) = self.scene.get_mut(binding) {
            cached.last_used_frame = frame;
            return cached.group.clone();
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
                            &binding.buffer,
                            std::mem::size_of::<super::uniforms::Scene3dUniforms>() as u64,
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&binding.shadow),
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
                        resource: wgpu::BindingResource::Sampler(&layouts.samplers.clamped),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(&binding.environment),
                    },
                ],
            },
        );
        // A group over a replaced buffer is never bound again, and would
        // hold that buffer alive. Every scene asks for its scene group, so no
        // group outlives the frame its buffer was replaced in.
        let buffer = &binding.buffer;
        self.scene.retain(|cached, _| cached.buffer == *buffer);
        if self
            .shadow
            .as_ref()
            .is_some_and(|(cached, _)| cached != buffer)
        {
            self.shadow = None;
        }
        self.scene.insert(
            binding.clone(),
            CachedGroup {
                group: group.clone(),
                last_used_frame: frame,
            },
        );
        group
    }

    /// The group of what `material` binds and the material sampler,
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
        let [base, metallic_roughness, normal, emissive, occlusion] =
            (material.samplings).map(|sampling| {
                wgpu::BindingResource::Sampler(layouts.samplers.material(device, sampling))
            });
        let group = self.create(
            device,
            &wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d Material BG"),
                layout: &layouts.pipelines.meshes.material_group,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: base,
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
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&material.emissive),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(&material.occlusion),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: metallic_roughness,
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: normal,
                    },
                    wgpu::BindGroupEntry {
                        binding: 10,
                        resource: emissive,
                    },
                    wgpu::BindGroupEntry {
                        binding: 11,
                        resource: occlusion,
                    },
                ],
            },
        );
        self.materials.insert(
            material.clone(),
            CachedGroup {
                group: group.clone(),
                last_used_frame: frame,
            },
        );
        group
    }

    /// The group of `card`'s picture and `sampler`, the painter's one, which is no part of the key.
    /// Marked used in `frame`.
    pub(super) fn card(
        &mut self,
        device: &wgpu::Device,
        layouts: &GroupLayouts<'_>,
        card: &CardBinding,
        sampler: &wgpu::Sampler,
        frame: u64,
    ) -> wgpu::BindGroup {
        if let Some(cached) = self.cards.get_mut(card) {
            cached.last_used_frame = frame;
            return cached.group.clone();
        }
        let [range_map, range_params] = card.range.entries();
        let group = self.create(
            device,
            &wgpu::BindGroupDescriptor {
                label: Some("FLUI Scene3d Card BG"),
                layout: &layouts.pipelines.cards.group,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&card.texture),
                    },
                    range_map,
                    range_params,
                ],
            },
        );
        self.cards.insert(
            card.clone(),
            CachedGroup {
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

    /// Drops the scene, material and card groups idle past `MAX_IDLE_FRAMES` at the end of
    /// `frame`, and every group `frame` did not bind while more than
    /// `MAX_CACHED_GROUPS` remain. A material or card group holds its textures
    /// alive, so the bound is on memory as much as on entries.
    pub(super) fn end_frame(&mut self, frame: u64) {
        end_frame_of(&mut self.scene, frame);
        end_frame_of(&mut self.materials, frame);
        end_frame_of(&mut self.cards, frame);
    }

    /// Drops the scene groups, so an evicted shadow atlas or environment map is freed.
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

/// [`BindGroupCache::end_frame`] of one kind of group.
fn end_frame_of<K: Eq + Hash>(groups: &mut FxHashMap<K, CachedGroup>, frame: u64) {
    groups.retain(|_, cached| frame.saturating_sub(cached.last_used_frame) <= MAX_IDLE_FRAMES);
    if groups.len() > MAX_CACHED_GROUPS {
        groups.retain(|_, cached| cached.last_used_frame >= frame);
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
