//! A still 3D scene's resolved image, kept by its window between frames (ADR-0473 §1, §2).
//!
//! A scene takes part when every material draws an image or a solid colour: its key,
//! [`SceneImageKey`], then holds every input its image depends on. A miss renders the
//! scene and notes its key for the frame; an image is admitted only when the slot's
//! previous frame that walked a scene rendered the same key, so a still scene renders
//! twice and then hits, and a scene whose camera moves every frame is never kept. What a
//! frame admits enters the cache once the frame's submission succeeds with no fault
//! ([`SceneImageCache::commit`]); a frame that fails or unwinds keys nothing.
//!
//! The images belong to the window's slot, not to the painter the windows share. The GPU
//! context lends every slot's [`SceneImageCache`] to the painter for a draw or a memory
//! pass, where the painter's [`SceneImageHolder`] is one cache-class holder of the ledger
//! (ADR-0461), aged by the draw tick and evicted by its one order. While no painter
//! exists, after a frame that faulted or unwound, the context reads the slots' caches in
//! place through [`UnlentCaches`], so the ledger still counts them and a pressure notice
//! still releases them.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;
use flui_painting::scene3d::{Scene3d, SurfaceContent};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::SpatialViewport;
use crate::{
    device::slot::SlotId,
    resources::{
        memory::{
            DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder, MemoryLedger,
        },
        texture_pool::{IDLE_EVICTION_DRAWS, PooledTexture, TexturePool},
    },
};

/// Everything a kept scene image depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SceneImageKey {
    /// [`Scene3d::content_hash`]; a hit compares the scenes as well.
    content: u64,
    /// The logical size's `f64` bits: the camera's aspect comes from it, so two
    /// viewports of one pixel size and two logical sizes draw two images.
    logical: (u64, u64),
    /// The image in device pixels, after the clamp.
    px: (u32, u32),
    /// The format the scene resolves into.
    format: wgpu::TextureFormat,
    /// The effective headroom bits (`1.0` unless a material samples an HDR or
    /// gain-mapped image, whose rendition depends on the window's headroom).
    headroom: u32,
}

impl SceneImageKey {
    /// The key of `scene` drawn into `viewport` in `format` at `headroom`; `None`
    /// when the scene does not take part.
    ///
    /// A scene takes part when every material draws an image or a solid colour. A 2D
    /// display-list surface may hold an external texture, whose `DrawOp::Texture`
    /// fingerprint hashes only its id, not the frame it shows, and a layer surface is
    /// recorded anew by the frame that draws it: a key could not see either change, so
    /// such a scene renders every frame.
    pub(super) fn of(
        scene: &Scene3d,
        viewport: SpatialViewport,
        format: wgpu::TextureFormat,
        headroom: f32,
    ) -> Option<Self> {
        let mut samples_headroom = false;
        let takes_part =
            scene
                .instances()
                .iter()
                .all(|instance| match &instance.material.base_color_texture {
                    None => true,
                    Some(SurfaceContent::Image(image)) => {
                        samples_headroom |=
                            !matches!(image.range(), flui_painting::paint::ImageRange::Sdr);
                        true
                    }
                    _ => false,
                });
        let effective = if samples_headroom { headroom } else { 1.0 };
        takes_part.then(|| Self {
            content: scene.content_hash(),
            logical: (viewport.logical.0.to_bits(), viewport.logical.1.to_bits()),
            px: viewport.px,
            format,
            headroom: if effective == 0.0 {
                0
            } else {
                effective.to_bits()
            },
        })
    }

    /// The bytes of the image the key names.
    fn bytes(&self) -> u64 {
        let texel = u64::from(self.format.block_copy_size(None).unwrap_or(4));
        u64::from(self.px.0) * u64::from(self.px.1) * texel
    }
}

/// The image a scene composites from.
pub(crate) enum ResolvedImage {
    /// Lent by the layer pool for this frame: back to it once composited.
    Pooled(PooledTexture),
    /// A view of an image its slot's cache owns.
    Kept(wgpu::TextureView),
}

impl ResolvedImage {
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        match self {
            Self::Pooled(texture) => texture.view(),
            Self::Kept(view) => view,
        }
    }

    /// Gives a pooled image back to `pool`. A kept image's texture belongs to its
    /// cache, never to the pool: giving it back leaves it there, on the composite's
    /// success and on its error path alike, so the pool never lends out a texture a
    /// key still points at.
    pub(crate) fn give_back(self, pool: &mut TexturePool) {
        match self {
            Self::Pooled(texture) => pool.release(texture),
            Self::Kept(_) => {}
        }
    }
}

/// One kept image and the scene it shows.
struct KeptImage {
    /// The scene drawn, compared on a hit so that a hash collision renders again.
    scene: Arc<Scene3d>,
    view: wgpu::TextureView,
    _texture: wgpu::Texture,
    bytes: u64,
    /// The draw that last used it.
    used: DrawTick,
}

impl KeptImage {
    fn new(device: &wgpu::Device, key: SceneImageKey, scene: &Arc<Scene3d>, now: DrawTick) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FLUI Scene3d Kept Image"),
            size: wgpu::Extent3d {
                width: key.px.0.max(1),
                height: key.px.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: key.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            scene: Arc::clone(scene),
            view,
            _texture: texture,
            bytes: key.bytes(),
            used: now,
        }
    }

    /// Whether the image shows `scene`.
    fn shows(&self, scene: &Scene3d) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.scene), scene) || *self.scene == *scene
    }
}

/// The scene images one window slot keeps, and what its frames rendered.
#[derive(Default)]
pub(crate) struct SceneImageCache {
    kept: FxHashMap<SceneImageKey, KeptImage>,
    kept_bytes: u64,
    /// The images the open frame admitted, which enter `kept` when it commits.
    admitted: Vec<(SceneImageKey, KeptImage)>,
    admitted_bytes: u64,
    /// The keys the last committed frame that walked a scene rendered.
    previous: SmallVec<[SceneImageKey; 2]>,
    /// The keys the open frame rendered.
    rendered: SmallVec<[SceneImageKey; 2]>,
    /// Whether the open frame walked a scene that takes part.
    walked: bool,
    now: DrawTick,
    dropped: DroppedBytes,
    texture_creations: u64,
    /// Whether the slot warned of a clamped viewport.
    clamp_warned: bool,
}

impl SceneImageCache {
    /// The image kept for `key` that shows `scene`, marked used by the open draw.
    ///
    /// The view handed out here is of a texture the cache owns, not the layer pool:
    /// the composite gives it back through [`ResolvedImage::give_back`], which leaves
    /// it with the cache on every exit, an error included, so no later acquire of the
    /// pool can draw over an image a key still points at.
    pub(crate) fn look_up(
        &mut self,
        key: &SceneImageKey,
        scene: &Scene3d,
    ) -> Option<wgpu::TextureView> {
        self.walked = true;
        if let Some(image) = self.kept.get_mut(key)
            && image.shows(scene)
        {
            image.used = self.now;
            return Some(image.view.clone());
        }
        // One scene drawn twice in a frame, or in two passes of a partial frame,
        // renders once.
        self.admitted
            .iter()
            .find(|(admitted, image)| admitted == key && image.shows(scene))
            .map(|(_, image)| image.view.clone())
    }

    /// Notes that the open frame rendered `scene` under `key`, completely: no mesh,
    /// material or pipeline skipped. When the slot's previous frame that walked a
    /// scene rendered the same key, the image is admitted: the view of a texture the
    /// cache makes for it, which the scene renders into and the cache keeps once the
    /// frame commits.
    pub(crate) fn rendered(
        &mut self,
        device: &wgpu::Device,
        key: SceneImageKey,
        scene: &Arc<Scene3d>,
    ) -> Option<wgpu::TextureView> {
        self.walked = true;
        if !self.rendered.contains(&key) {
            self.rendered.push(key);
        }
        if !self.previous.contains(&key) {
            return None;
        }
        let image = KeptImage::new(device, key, scene, self.now);
        self.texture_creations = self.texture_creations.saturating_add(1);
        let view = image.view.clone();
        self.admitted_bytes = self.admitted_bytes.saturating_add(image.bytes);
        self.admitted.push((key, image));
        Some(view)
    }

    /// The open frame's submission succeeded and no fault was captured: its
    /// admitted images are kept, and when it walked a scene its renders are the ones
    /// the next frame's admissions look at.
    pub(crate) fn commit(&mut self) {
        for (key, image) in self.admitted.drain(..) {
            self.kept_bytes = self.kept_bytes.saturating_add(image.bytes);
            if let Some(replaced) = self.kept.insert(key, image) {
                self.kept_bytes = self.kept_bytes.saturating_sub(replaced.bytes);
                self.dropped.add(MemoryClass::Cache, replaced.bytes);
            }
        }
        self.admitted_bytes = 0;
        if std::mem::take(&mut self.walked) {
            self.previous = std::mem::take(&mut self.rendered);
        } else {
            self.rendered.clear();
        }
    }

    /// The open frame ended without [`Self::commit`]: what it admitted goes, and
    /// what it rendered counts for no later admission.
    pub(crate) fn discard(&mut self) {
        for (_, image) in self.admitted.drain(..) {
            self.dropped.add(MemoryClass::Pinned, image.bytes);
        }
        self.admitted_bytes = 0;
        self.rendered.clear();
        self.walked = false;
    }

    /// Drops every kept image and resets the admission history when the window
    /// slot's headroom changes (ADR-0477 §3), retiring their bytes on the next
    /// ledger report.
    pub(crate) fn clear(&mut self) {
        self.discard();
        let bytes = std::mem::take(&mut self.kept_bytes);
        self.kept.clear();
        self.dropped.add(MemoryClass::Cache, bytes);
        self.previous.clear();
    }

    /// Whether this is the slot's first clamped viewport, which it warns of.
    pub(crate) fn first_clamp(&mut self) -> bool {
        !std::mem::replace(&mut self.clamp_warned, true)
    }

    /// The images kept.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn len(&self) -> usize {
        self.kept.len()
    }

    /// Retires what the cache holds on `ledger`, as it goes with a slot that
    /// detached while no painter holds the caches.
    pub(crate) fn retire_on(self, ledger: &mut MemoryLedger) {
        let mut dropped = DroppedBytes::default();
        self.release_into(&mut dropped);
        ledger.retire_dropped(MemoryHolderKind::SceneImages, &mut dropped);
    }

    /// Hands what the cache holds to `dropped`, as it goes with its slot.
    fn release_into(mut self, dropped: &mut DroppedBytes) {
        self.discard();
        dropped.add(MemoryClass::Cache, self.kept_bytes);
        for class in [MemoryClass::Cache, MemoryClass::Pinned] {
            dropped.add(class, self.dropped.take(class));
        }
    }

    fn oldest_used(&self, now: DrawTick) -> Option<DrawTick> {
        self.kept
            .values()
            .map(|image| image.used)
            .filter(|used| *used < now)
            .min()
    }

    fn evict(&mut self, before: DrawTick, need: u64) -> u64 {
        let mut released = 0_u64;
        while released < need {
            let Some(oldest) = self
                .kept
                .iter()
                .filter(|(_, image)| image.used < before)
                .min_by_key(|(_, image)| image.used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some(image) = self.kept.remove(&oldest) {
                self.kept_bytes = self.kept_bytes.saturating_sub(image.bytes);
                self.dropped.add(MemoryClass::Cache, image.bytes);
                released = released.saturating_add(image.bytes);
            }
        }
        released
    }
}

/// The scene images the painter draws and ages with: every slot's cache, lent by the
/// GPU context for a draw or a memory pass, and its own for a frame drawn without a
/// slot. One cache-class holder of the ledger.
#[derive(Default)]
pub(crate) struct SceneImageHolder {
    own: SceneImageCache,
    lent: Vec<(SlotId, SceneImageCache)>,
    /// The index in `lent` of the slot being drawn; `None` draws with `own`.
    drawing: Option<usize>,
    /// What the caches of detached slots held, retired at the next report.
    dropped: DroppedBytes,
}

impl SceneImageHolder {
    /// The cache the frame being drawn looks up.
    pub(crate) fn drawing_mut(&mut self) -> &mut SceneImageCache {
        match self.drawing.and_then(|index| self.lent.get_mut(index)) {
            Some((_, cache)) => cache,
            None => &mut self.own,
        }
    }

    pub(crate) fn take_creations(&mut self) -> u64 {
        let mut total = std::mem::take(&mut self.own.texture_creations);
        for (_, cache) in &mut self.lent {
            total = total.saturating_add(std::mem::take(&mut cache.texture_creations));
        }
        total
    }

    /// Lends `slot`'s cache; `drawing` when its frame is the one drawn.
    pub(crate) fn lend(&mut self, slot: SlotId, cache: SceneImageCache, drawing: bool) {
        if drawing {
            self.drawing = Some(self.lent.len());
        }
        self.lent.push((slot, cache));
    }

    /// Hands every lent cache back.
    pub(crate) fn take_back(&mut self) -> std::vec::Drain<'_, (SlotId, SceneImageCache)> {
        self.drawing = None;
        self.lent.drain(..)
    }

    /// The cache of a slot that detached: what it held retires after the work that
    /// may read it.
    pub(crate) fn drop_detached(&mut self, cache: SceneImageCache) {
        cache.release_into(&mut self.dropped);
    }

    /// The bytes of detached caches not yet reported to the ledger.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn unreported_detached_bytes(&self) -> u64 {
        self.dropped.total()
    }

    fn caches(&self) -> impl Iterator<Item = &SceneImageCache> {
        std::iter::once(&self.own).chain(self.lent.iter().map(|(_, cache)| cache))
    }

    fn caches_mut(&mut self) -> SmallVec<[&mut SceneImageCache; 4]> {
        std::iter::once(&mut self.own)
            .chain(self.lent.iter_mut().map(|(_, cache)| cache))
            .collect()
    }
}

impl MemoryHolder for SceneImageHolder {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        report.dropped(MemoryHolderKind::SceneImages, &mut self.dropped);
        report_caches(&mut self.caches_mut(), report);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        for cache in self.caches_mut() {
            cache.now = now;
        }
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        oldest_in(self.caches(), class, now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        evict_oldest_in(&mut self.caches_mut(), class, before, need)
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        cache_max_age(class)
    }
}

/// Every slot's cache read in place, a holder of the ledger while no painter holds
/// them lent: after a frame that faulted or unwound, until the next painter.
pub(crate) struct UnlentCaches<'a>(SmallVec<[&'a mut SceneImageCache; 4]>);

impl<'a> FromIterator<&'a mut SceneImageCache> for UnlentCaches<'a> {
    fn from_iter<I: IntoIterator<Item = &'a mut SceneImageCache>>(caches: I) -> Self {
        Self(caches.into_iter().collect())
    }
}

impl MemoryHolder for UnlentCaches<'_> {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        report_caches(&mut self.0, report);
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        oldest_in(self.0.iter().map(|cache| &**cache), class, now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        evict_oldest_in(&mut self.0, class, before, need)
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        cache_max_age(class)
    }
}

/// Reports what `caches` keep: the kept images as cache, the open frame's admitted
/// ones as pinned, and what each dropped since.
fn report_caches(caches: &mut [&mut SceneImageCache], report: &mut HolderReport<'_>) {
    let kind = MemoryHolderKind::SceneImages;
    for cache in caches {
        report.held(kind, MemoryClass::Cache, cache.kept_bytes);
        report.held(kind, MemoryClass::Pinned, cache.admitted_bytes);
        report.dropped(kind, &mut cache.dropped);
    }
}

/// The draw that last used the oldest kept image of `caches`, before `now`.
fn oldest_in<'c>(
    caches: impl Iterator<Item = &'c SceneImageCache>,
    class: MemoryClass,
    now: DrawTick,
) -> Option<DrawTick> {
    if class != MemoryClass::Cache {
        return None;
    }
    caches.filter_map(|cache| cache.oldest_used(now)).min()
}

/// Evicts the kept images of `caches` used before `before`, the oldest across every
/// cache first, as the ledger's order asks, until `need` bytes are released.
fn evict_oldest_in(
    caches: &mut [&mut SceneImageCache],
    class: MemoryClass,
    before: DrawTick,
    need: u64,
) -> Evicted {
    if class != MemoryClass::Cache {
        return Evicted::default();
    }
    let mut released = 0_u64;
    while released < need {
        let oldest = caches
            .iter()
            .enumerate()
            .filter_map(|(index, cache)| Some((cache.oldest_used(before)?, index)))
            .min();
        let Some((used, index)) = oldest else {
            break;
        };
        let step = caches[index].evict(used.next(), need - released);
        if step == 0 {
            break;
        }
        released = released.saturating_add(step);
    }
    Evicted { bytes: released }
}

/// A kept image unused for [`IDLE_EVICTION_DRAWS`] draws goes whatever the budget.
fn cache_max_age(class: MemoryClass) -> Option<u64> {
    (class == MemoryClass::Cache).then_some(IDLE_EVICTION_DRAWS)
}

#[cfg(all(test, feature = "testing"))]
mod tests;
