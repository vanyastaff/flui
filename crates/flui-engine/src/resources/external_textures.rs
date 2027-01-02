//! The textures a slot samples for its external textures: an image the slot
//! uploaded, or the planes of a surface a producer lent (ADR-0444), which
//! [`import`] brings to the device without copying a texel.
//!
//! A raw wgpu import is a trusted boundary: callers must supply textures from
//! the painter's device and must not destroy them while recorded/submitted work
//! uses them. wgpu exposes no device-provenance or destroyed-state query here.
//! The owner stamp checks engine lease routing; it does not prove raw provenance.
//! A lease freezes allocation and interpretation, not texels. Ordered writes to
//! the same allocation remain visible at submission; no pixel snapshot is made.
//! A lease of a lent surface also holds its `SurfaceAccess`, so the producer
//! hears the surface's end only when no recorded or submitted work reads it.
//!
//! The registry is reached through the painter, so its public types reach the
//! crate root with the painter: only under `testing`, for the benches.
#![cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports this module's types only under `testing`, for the benches"
    )
)]

pub(crate) mod import;

use crate::{
    device::domain::DeviceDomain,
    device::slot::SlotId,
    error::{ExternalTextureError, Result},
    resources::memory::{
        DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder,
    },
    resources::texture_cache::TexelRoute,
};
use flui_foundation::MemoryHolderKind;
use flui_foundation::ShortSort as _;
use flui_foundation::geometry::{Point, Rect};
use flui_layer::{
    SurfaceAccess, SurfaceAlpha, SurfaceBufferKey, SurfaceFormat, SurfaceRefusal, YuvColor,
};
use flui_painting::paint::TextureId;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Weak};

/// Default sampling used by the resource-sampling draw entry point.
/// Explicit per-draw FilterQuality overrides this default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExternalSampling {
    /// Sample the nearest texel, without mipmaps.
    Nearest,
    /// Bilinear sampling of mip zero; no mipmapping or anisotropy is promised.
    Linear,
}

/// How the encoded source components represent coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "testing",
    expect(
        clippy::exhaustive_enums,
        reason = "encoded coverage is opaque, straight or premultiplied"
    )
)]
pub enum ExternalAlpha {
    /// Coverage is one; the stored alpha channel is ignored.
    Opaque,
    /// Encoded RGB is independent of alpha.
    Straight,
    /// Encoded RGB has already been multiplied by alpha.
    Premultiplied,
}

impl ExternalAlpha {
    /// How a draw reads texels of this alpha.
    pub(crate) const fn route(self) -> TexelRoute {
        match self {
            Self::Opaque | Self::Premultiplied => TexelRoute::Sampled,
            Self::Straight => TexelRoute::Walked,
        }
    }
}

/// Color representation admitted by the current texture pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExternalColorEncoding {
    /// Nonlinear sRGB components in an unorm view, blended in encoded space.
    /// This does not advertise a linear-light, wide-gamut or HDR pipeline.
    EncodedSrgb,
    /// Two planes of 4:2:0 Y'CbCr, 8-bit luma and interleaved 8-bit chroma at
    /// half its size, converted to nonlinear R'G'B' in the fragment that
    /// samples them (ADR-0444).
    Nv12(YuvColor),
    /// Two planes of 4:2:0 Y'CbCr, 10-bit luma and interleaved 10-bit chroma in
    /// the high bits of 16-bit unorm planes (`R16Unorm` and `Rg16Unorm`),
    /// converted to nonlinear R'G'B' in the fragment that samples them (ADR-0444).
    P010(YuvColor),
}

/// Explicit interpretation of an imported allocation. Dimensions and format
/// come from the texture rather than caller-supplied duplicate metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ExternalTextureDescriptor {
    /// Default sampling for draws that select resource sampling.
    pub sampling: ExternalSampling,
    /// Source alpha representation; no unknown/default assumption is accepted.
    pub alpha: ExternalAlpha,
    /// Source color representation.
    pub color: ExternalColorEncoding,
}

impl ExternalTextureDescriptor {
    /// A descriptor that states all three interpretations; none has a default.
    #[must_use]
    pub const fn new(
        sampling: ExternalSampling,
        alpha: ExternalAlpha,
        color: ExternalColorEncoding,
    ) -> Self {
        Self {
            sampling,
            alpha,
            color,
        }
    }
}

/// Maximum cached external-surface GPU imports kept per slot registry.
/// Hardware decoder pools hold 4-18 buffers; 32 leaves headroom for two
/// simultaneous streams without unbounded growth.
const MAX_CACHED_IMPORTS: usize = 32;

/// Number of unused draws after which a cached external-surface import is aged
/// out by [`MemoryLedger`](crate::resources::memory::MemoryLedger) even under
/// ample budget.
const MAX_IMPORT_CACHE_AGE: u64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ImportCacheKey {
    texture_id: u64,
    buffer: SurfaceBufferKey,
}

#[derive(Debug)]
struct ImportedPlanes {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The chroma plane of a two-plane allocation and its view; for a single
    /// multi-planar NV12 or P010 resource the texture is `None` and the view
    /// reads `TextureAspect::Plane1` of `texture`.
    chroma: Option<(Option<wgpu::Texture>, wgpu::TextureView)>,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
}

#[derive(Debug)]
struct CachedSurfaceImport {
    planes: Arc<ImportedPlanes>,
    surface_format: SurfaceFormat,
    bytes: u64,
    /// The draw tick that last used this entry, or `None` when touched during
    /// `KeptTextures::prepare` before `FramePainter::begin_draw` stamps the
    /// upcoming draw's tick.
    last_used: Option<DrawTick>,
}

#[derive(Debug)]
struct ExternalAllocation {
    planes: Arc<ImportedPlanes>,
    descriptor: ExternalTextureDescriptor,
    /// Whether this allocation was created internally by [`ExternalTextureRegistry::upload`]
    /// and can receive subsequent same-size RGBA8 CPU updates in place.
    cpu_uploaded: bool,
    _registry_owner: Arc<()>,
    _generation: u64,
    domain: Weak<DeviceDomain>,
    /// The access to the producer's surface these planes were imported from.
    /// Declared last: the planes above are released first (when uncached), and
    /// the access ends, telling the producer its buffer is free, only after
    /// them.
    access: Option<SurfaceAccess>,
}

/// Cache key for a Y'CbCr conversion uniform buffer: matrix, range and bit depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct YuvConversionKey {
    pub(crate) color: flui_layer::YuvColor,
    /// `true` for 10-bit P010 stored in the high bits of 16-bit unorm planes;
    /// `false` for 8-bit NV12.
    pub(crate) p010: bool,
}

/// Engine-only strong allocation snapshot captured at lowering/recording.
/// Weak owner routing avoids a completion callback/queue/Domain ownership cycle.
#[derive(Clone, Debug)]
pub(crate) struct ExternalAllocationLease(Arc<ExternalAllocation>);

/// Weak reference held by replay's cross-frame external bind-group cache so
/// caching a bind group neither keeps an unregistered allocation alive past
/// GPU completion nor permits heap-address ABA reuse while the weak block lives.
#[derive(Clone, Debug)]
pub(crate) struct ExternalWeakAllocation(Weak<ExternalAllocation>);

impl ExternalWeakAllocation {
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() != 0
    }

    pub(crate) fn matches(&self, lease: &ExternalAllocationLease) -> bool {
        std::ptr::eq(self.0.as_ptr(), Arc::as_ptr(&lease.0)) && self.is_alive()
    }
}

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
#[derive(Clone, Debug)]
pub(crate) struct ExternalAllocationProbe(Weak<ExternalAllocation>);

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
impl ExternalAllocationProbe {
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() != 0
    }
}

impl ExternalAllocationLease {
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn lifetime_probe(&self) -> ExternalAllocationProbe {
        ExternalAllocationProbe(Arc::downgrade(&self.0))
    }

    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.0.planes.view
    }
    /// The chroma plane's view and the conversion of its samples, for a
    /// two-plane Y'CbCr allocation.
    pub(crate) fn chroma(&self) -> Option<(&wgpu::TextureView, YuvConversionKey)> {
        let (_, view) = self.0.planes.chroma.as_ref()?;
        match self.0.descriptor.color {
            ExternalColorEncoding::Nv12(color) => {
                Some((view, YuvConversionKey { color, p010: false }))
            }
            ExternalColorEncoding::P010(color) => {
                Some((view, YuvConversionKey { color, p010: true }))
            }
            ExternalColorEncoding::EncodedSrgb => None,
        }
    }
    pub(crate) fn descriptor(&self) -> ExternalTextureDescriptor {
        self.0.descriptor
    }
    pub(crate) fn size(&self) -> (u32, u32) {
        self.0.planes.size
    }
    pub(crate) fn is_for_domain(&self, domain: &DeviceDomain) -> bool {
        self.0.domain.as_ptr() == std::ptr::from_ref(domain)
    }
    pub(crate) fn allocation_key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub(crate) fn is_same_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn downgrade(&self) -> ExternalWeakAllocation {
        ExternalWeakAllocation(Arc::downgrade(&self.0))
    }
}

impl From<ExternalAllocationLease> for crate::device::domain::SubmittedKeepAlive {
    fn from(lease: ExternalAllocationLease) -> Self {
        let domain = lease.0.domain.clone();
        Self::new(domain, lease.0)
    }
}

impl ExternalAllocationLease {
    fn can_write_rgba8_in_place(&self, expected_size: (u32, u32)) -> bool {
        self.0.cpu_uploaded
            && self.0.access.is_none()
            && self.0.planes.chroma.is_none()
            && self.0.planes.size == expected_size
            && self.0.planes.format == wgpu::TextureFormat::Rgba8Unorm
            && self
                .0
                .planes
                .usage
                .contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
    }
}

/// Immutable registered allocation information. No texture/view mutation or
/// destroy authority is exposed; recorded leases survive removal/replacement.
#[derive(Debug)]
pub struct ExternalTextureEntry {
    lease: ExternalAllocationLease,
}

impl ExternalTextureEntry {
    /// Interpretation preserved by update.
    #[must_use]
    pub fn descriptor(&self) -> ExternalTextureDescriptor {
        self.lease.descriptor()
    }
    /// Actual mip-zero dimensions in device pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.lease.size()
    }
    pub(crate) fn lease(&self) -> &ExternalAllocationLease {
        &self.lease
    }
}

/// Maximum distinct unregistered texture ids tracked per slot before
/// coalescing into a single overflow rect (ADR-0463 §3).
const MAX_OWED_TEXTURES_PER_SLOT: usize = 64;

/// Maximum pending damage rects queued per slot before unioning additional
/// entries into the last rect.
const MAX_READY_DAMAGE_PER_SLOT: usize = flui_layer::Region::MAX;

/// Bounded per-slot record of bounds left out because an unregistered texture
/// was sampled (ADR-0463 §3).
#[derive(Debug, Default)]
pub(crate) struct SlotOwedBounds {
    by_id: FxHashMap<TextureId, Rect<i32>>,
    /// Union of bounds for missing textures beyond `MAX_OWED_TEXTURES_PER_SLOT`,
    /// promoted whenever any texture registers.
    overflow: Option<Rect<i32>>,
}

impl SlotOwedBounds {
    /// Whether no missing-texture bounds are recorded.
    pub(crate) fn is_empty(&self) -> bool {
        self.by_id.is_empty() && self.overflow.is_none()
    }

    fn clear(&mut self) {
        self.by_id.clear();
        self.overflow = None;
    }

    fn insert(&mut self, id: TextureId, bounds: Rect<i32>) {
        if bounds.right() <= bounds.left() || bounds.bottom() <= bounds.top() {
            return;
        }
        if let Some(existing) = self.by_id.get_mut(&id) {
            *existing = union_pixel_rects(*existing, bounds);
            return;
        }
        if self.by_id.len() < MAX_OWED_TEXTURES_PER_SLOT {
            self.by_id.insert(id, bounds);
        } else {
            self.overflow = Some(match self.overflow {
                Some(existing) => union_pixel_rects(existing, bounds),
                None => bounds,
            });
        }
    }

    fn merge(&mut self, other: Self) {
        for (id, bounds) in other.by_id {
            self.insert(id, bounds);
        }
        if let Some(bounds) = other.overflow {
            self.overflow = Some(match self.overflow {
                Some(existing) => union_pixel_rects(existing, bounds),
                None => bounds,
            });
        }
    }

    fn take_for_register(&mut self, id: TextureId) -> Option<Rect<i32>> {
        let exact = self.by_id.remove(&id);
        let overflow = self.overflow.take();
        match (exact, overflow) {
            (Some(a), Some(b)) => Some(union_pixel_rects(a, b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

/// Appends `bounds` to `rects`, coalescing into the last entry past
/// `MAX_READY_DAMAGE_PER_SLOT`.
fn push_bounded_damage(rects: &mut Vec<Rect<i32>>, bounds: Rect<i32>) {
    if rects.len() < MAX_READY_DAMAGE_PER_SLOT {
        rects.push(bounds);
    } else if let Some(last) = rects.last_mut() {
        *last = union_pixel_rects(*last, bounds);
    }
}

/// Imported allocations owned by one painter/device domain.
/// Reach this registry through FramePainter's registry accessors.
#[derive(Debug)]
pub struct ExternalTextureRegistry {
    textures: FxHashMap<u64, ExternalTextureEntry>,
    /// Cached GPU imports keyed by `(TextureId, SurfaceBufferKey)` so a
    /// decoder cycling a fixed buffer pool reuses its imported textures and
    /// views without re-opening OS handles every frame (ADR-0444).
    import_cache: FxHashMap<ImportCacheKey, CachedSurfaceImport>,
    cached_bytes: u64,
    dropped: DroppedBytes,
    current_tick: DrawTick,
    /// Per-slot bounds left out because an unregistered texture id was sampled
    /// (ADR-0463 §3). Replaced on each full frame the slot records; when a
    /// matching id registers, its bounds move to `ready_damage` for that slot.
    owed_bounds: FxHashMap<Option<SlotId>, SlotOwedBounds>,
    /// Per-slot bounds whose missing texture has since registered, drained into
    /// the slot's `DamageTracker` before planning the next frame.
    ready_damage: FxHashMap<Option<SlotId>, Vec<Rect<i32>>>,
    owner: Arc<()>,
    generation: u64,
    domain: Weak<DeviceDomain>,
    max_dimension: u32,
    #[cfg(test)]
    cache_hits: usize,
    #[cfg(test)]
    cache_misses: usize,
    texture_creations: u64,
    /// The fault the next upload raises: a `Validation` one is wgpu's own
    /// refusal of an allocation of no texels; wgpu cannot be made to run out
    /// of memory or fail inside, so those are handed to the device's handler.
    #[cfg(test)]
    refusal: Option<flui_foundation::GpuFault>,
}

impl ExternalTextureRegistry {
    pub(crate) fn new(domain: &Arc<DeviceDomain>) -> Self {
        Self {
            textures: FxHashMap::default(),
            import_cache: FxHashMap::default(),
            cached_bytes: 0,
            dropped: DroppedBytes::default(),
            current_tick: DrawTick::default(),
            owed_bounds: FxHashMap::default(),
            ready_damage: FxHashMap::default(),
            owner: Arc::new(()),
            generation: 0,
            domain: Arc::downgrade(domain),
            max_dimension: domain.device().limits().max_texture_dimension_2d,
            #[cfg(test)]
            cache_hits: 0,
            #[cfg(test)]
            cache_misses: 0,
            texture_creations: 0,
            #[cfg(test)]
            refusal: None,
        }
    }

    /// Textures [`Self::upload`] created since the last read.
    pub(crate) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
    }

    /// Replaces `slot`'s recorded missing-texture bounds at the start of a full
    /// frame (ADR-0463 §3).
    pub(crate) fn clear_slot_owed(&mut self, slot: Option<SlotId>) {
        if let Some(owed) = self.owed_bounds.get_mut(&slot) {
            owed.clear();
        }
    }

    /// Records that `slot` left out `bounds` (in whole device pixels) because
    /// `id` was not registered (ADR-0463 §3). Multiple chunks missing the same
    /// id union their bounds; ids past `MAX_OWED_TEXTURES_PER_SLOT` coalesce
    /// into the slot's overflow rect.
    pub(crate) fn note_missing_texture(
        &mut self,
        slot: Option<SlotId>,
        id: TextureId,
        bounds: Rect<i32>,
    ) {
        if bounds.right() <= bounds.left() || bounds.bottom() <= bounds.top() {
            return;
        }
        self.owed_bounds.entry(slot).or_default().insert(id, bounds);
    }

    /// Moves any owed bounds for `id` across every slot into `ready_damage` so
    /// each slot's `DamageTracker` redraws the previously blank region.
    fn promote_owed_on_register(&mut self, id: TextureId) {
        for (&slot, owed) in &mut self.owed_bounds {
            if let Some(bounds) = owed.take_for_register(id) {
                push_bounded_damage(self.ready_damage.entry(slot).or_default(), bounds);
            }
        }
    }

    /// Drains the bounds whose previously missing textures have now registered
    /// for `slot`, to be marked on the slot's `DamageTracker` (ADR-0463 §3).
    pub(crate) fn drain_owed_damage(&mut self, slot: Option<SlotId>) -> Vec<Rect<i32>> {
        self.ready_damage
            .get_mut(&slot)
            .map_or_else(Vec::new, std::mem::take)
    }

    /// Takes `slot`'s pending missing-texture bounds out (used when
    /// transferring owed bounds from a shared painter into a slot's
    /// `KeptTextures`).
    pub(crate) fn take_slot_owed(&mut self, slot: Option<SlotId>) -> SlotOwedBounds {
        self.owed_bounds.remove(&slot).unwrap_or_default()
    }

    /// Merges `owed` into `slot`'s missing-texture bounds.
    pub(crate) fn restore_slot_owed(&mut self, slot: Option<SlotId>, owed: SlotOwedBounds) {
        if owed.is_empty() {
            return;
        }
        self.owed_bounds.entry(slot).or_default().merge(owed);
    }

    /// Drops all owed-bounds bookkeeping for a detached slot.
    pub(crate) fn remove_slot(&mut self, slot: SlotId) {
        self.owed_bounds.remove(&Some(slot));
        self.ready_damage.remove(&Some(slot));
    }

    /// Whether this registry's allocations are on `domain`'s device.
    pub(crate) fn is_on(&self, domain: &Arc<DeviceDomain>) -> bool {
        std::ptr::eq(self.domain.as_ptr(), Arc::as_ptr(domain))
    }

    /// Upload each frame of `updates` as its texture's current allocation
    /// and release the retired textures (see
    /// [`FramePainter::apply_texture_updates`](crate::painter::FramePainter::apply_texture_updates)).
    ///
    /// # Errors
    /// The first frame refused; every other frame and every retirement is
    /// still applied. [`Error::DeviceLost`](crate::error::Error::DeviceLost)
    /// for every frame once the registry's device is gone.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn apply(&mut self, updates: flui_layer::TextureUpdates) -> Result<()> {
        let flui_layer::TextureUpdates {
            frames, retired, ..
        } = updates;
        for id in retired {
            self.unregister(id);
        }
        if frames.is_empty() {
            return Ok(());
        }
        let Some(domain) = self.domain.upgrade() else {
            return Err(crate::error::Error::DeviceLost);
        };
        let mut first_error = None;
        for (id, frame) in frames {
            if let Err(error) = self.upload(&domain, id, &frame) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Upload `frame` as `id`'s allocation: in place for one of the same
    /// size, registered anew for another.
    fn upload(
        &mut self,
        domain: &DeviceDomain,
        id: TextureId,
        frame: &flui_painting::paint::Image,
    ) -> Result<()> {
        let size = wgpu::Extent3d {
            width: frame.width(),
            height: frame.height(),
            depth_or_array_layers: 1,
        };
        // A CPU frame is sampled as encoded-SDR RGBA8, the one one-plane format
        // `validate` admits for it; a wide image keeps its range through the image
        // cache, not here.
        if frame.pixels() != flui_painting::paint::ImagePixels::Rgba8 {
            return Err(ExternalTextureError::UnsupportedFormat {
                format: wgpu::TextureFormat::Rgba16Float,
            }
            .into());
        }
        // Refuse before allocating: wgpu rejects these extents itself.
        check_frame_size(self.max_dimension, (frame.width(), frame.height()))?;
        let pixels = frame_pixels(frame)?;
        #[cfg(test)]
        let refusal = self.refusal.take();
        #[cfg(test)]
        let has_refusal = refusal.is_some();
        #[cfg(not(test))]
        let has_refusal = false;

        if !has_refusal
            && let Some(entry) = self.textures.get(&id.get())
            && entry
                .lease
                .can_write_rgba8_in_place((size.width, size.height))
        {
            domain.queue().write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &entry.lease.0.planes.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * size.width),
                    rows_per_image: Some(size.height),
                },
                size,
            );
            return Ok(());
        }

        #[cfg(test)]
        let allocated = if refusal == Some(flui_foundation::GpuFault::Validation) {
            wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            }
        } else {
            size
        };
        #[cfg(not(test))]
        let allocated = size;
        self.texture_creations = self.texture_creations.saturating_add(1);
        let texture = domain.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("external texture frame"),
            size: allocated,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        #[cfg(test)]
        if let Some(fault) = refusal.filter(|fault| *fault != flui_foundation::GpuFault::Validation)
        {
            let _recorded = domain.frame_errors().inject(fault);
        }
        domain.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * size.width),
                rows_per_image: Some(size.height),
            },
            size,
        );
        let same_size = self
            .get(id)
            .is_some_and(|entry| entry.size() == (size.width, size.height));
        if same_size {
            self.update(id, texture)?;
            if let Some(entry) = self.textures.get_mut(&id.get()) {
                Arc::get_mut(&mut entry.lease.0)
                    .expect("BUG: freshly allocated ExternalAllocation has one strong reference")
                    .cpu_uploaded = true;
            }
            Ok(())
        } else {
            // A refused allocation leaves the previous image registered, as
            // the kept images hold it.
            let previous = self.textures.remove(&id.get());
            let descriptor = ExternalTextureDescriptor::new(
                ExternalSampling::Linear,
                ExternalAlpha::Straight,
                ExternalColorEncoding::EncodedSrgb,
            );
            let registered = self.register(id, texture, descriptor);
            if registered.is_ok()
                && let Some(entry) = self.textures.get_mut(&id.get())
            {
                Arc::get_mut(&mut entry.lease.0)
                    .expect("BUG: freshly allocated ExternalAllocation has one strong reference")
                    .cpu_uploaded = true;
            }
            if registered.is_err()
                && let Some(previous) = previous
            {
                self.textures.insert(id.get(), previous);
            }
            registered
        }
    }

    /// Import an allocation under an unused logical ID.
    ///
    /// The caller guarantees device provenance, valid encoded-SDR texels and
    /// absence of raw destroy while leases are live. Texture clones can still
    /// change texels; registration does not copy them or issue revision wakes.
    ///
    /// # Errors
    /// Duplicate IDs, unsupported texture metadata or generation exhaustion.
    /// Validation precedes engine view allocation; rejection leaves the registry
    /// unchanged. Raw foreign/destroyed handles remain trusted misuse.
    pub fn register(
        &mut self,
        id: TextureId,
        texture: wgpu::Texture,
        descriptor: ExternalTextureDescriptor,
    ) -> Result<()> {
        if self.textures.contains_key(&id.get()) {
            return Err(ExternalTextureError::Duplicate { id: id.get() }.into());
        }
        self.validate(&texture, None, descriptor.color)?;
        let entry = self.allocate(texture, None, descriptor, None)?;
        self.textures.insert(id.get(), entry);
        self.promote_owed_on_register(id);
        Ok(())
    }

    /// Replace an allocation while preserving its size, format and descriptor.
    /// Existing recorded leases retain the old allocation. To change policy,
    /// explicitly unregister and register; no texel snapshot or wake is implied.
    /// The caller retains the raw-import provenance/destroy obligations.
    ///
    /// # Errors
    /// Unknown ID, unsupported metadata, incompatible size/format or generation
    /// exhaustion. Every returned error preserves the previous entry.
    pub fn update(&mut self, id: TextureId, texture: wgpu::Texture) -> Result<()> {
        let previous = self
            .textures
            .get(&id.get())
            .ok_or_else(|| ExternalTextureError::Unknown { id: id.get() })?;
        self.validate(&texture, None, previous.descriptor().color)?;
        let size = (texture.width(), texture.height());
        let format = texture.format();
        if size != previous.size() || format != previous.lease.0.planes.format {
            return Err(ExternalTextureError::IncompatibleReplacement {
                expected_size: previous.size(),
                actual_size: size,
                expected_format: previous.lease.0.planes.format,
                actual_format: format,
            }
            .into());
        }
        let descriptor = previous.descriptor();
        let entry = self.allocate(texture, None, descriptor, None)?;
        self.textures.insert(id.get(), entry);
        self.promote_owed_on_register(id);
        Ok(())
    }

    /// Import `access`'s surface as `id`'s allocation through `importer`,
    /// replacing whatever `id` showed: no texel is copied, and the allocation
    /// holds the access until every frame that sampled it has run.
    ///
    /// When `access` carries a [`SurfaceBufferKey`], a matching cached import
    /// on this device is reused directly without calling `importer` or
    /// creating new GPU textures or views.
    ///
    /// # Errors
    /// The refusal, also recorded on `access` for `domain`; `id` keeps its
    /// previous allocation.
    pub(crate) fn import(
        &mut self,
        domain: &DeviceDomain,
        id: TextureId,
        access: &SurfaceAccess,
        importer: import::SurfaceImporter,
    ) -> std::result::Result<(), SurfaceRefusal> {
        let imported = (|| {
            let (width, height) = access.size();
            if width == 0
                || height == 0
                || width > self.max_dimension
                || height > self.max_dimension
            {
                return Err(SurfaceRefusal::Size);
            }
            if let Some(buffer) = access.buffer_key() {
                let cache_key = ImportCacheKey {
                    texture_id: id.get(),
                    buffer,
                };
                if let Some(cached) = self.import_cache.get_mut(&cache_key) {
                    if cached.planes.size == (width, height)
                        && cached.surface_format == access.format()
                    {
                        cached.last_used = None;
                        let planes = Arc::clone(&cached.planes);
                        let descriptor = surface_descriptor(access.format())
                            .ok_or(SurfaceRefusal::Unsupported)?;
                        let entry = self
                            .allocate_from_planes(planes, descriptor, Some(access.clone()))
                            .map_err(|_| SurfaceRefusal::Layout)?;
                        self.textures.insert(id.get(), entry);
                        self.promote_owed_on_register(id);
                        #[cfg(test)]
                        {
                            self.cache_hits += 1;
                        }
                        return Ok(());
                    }
                    // Producer reused a key with a changed size or format: drop
                    // the stale entry before re-importing.
                    self.evict_cache_key(&cache_key);
                }
            }
            let planes = importer(domain.device(), access)?;
            #[cfg(test)]
            {
                self.cache_misses += 1;
            }
            self.install(id, planes, access).map_err(|error| {
                tracing::debug!(target: "flui.gpu", %error, "imported planes do not fit their surface");
                SurfaceRefusal::Layout
            })
        })();
        match imported {
            Ok(()) => access.mark_sampled_on(domain.id()),
            Err(refusal) => access.refuse_on(domain.id(), refusal),
        }
        imported
    }

    /// Make `planes`, imported from `access`'s surface, `id`'s allocation.
    ///
    /// # Errors
    /// Planes that do not fit the surface's format and size, or generation
    /// exhaustion; `id` keeps its previous allocation.
    pub(crate) fn install(
        &mut self,
        id: TextureId,
        planes: import::SurfacePlanes,
        access: &SurfaceAccess,
    ) -> Result<()> {
        let import::SurfacePlanes { first, chroma } = planes;
        let Some(descriptor) = surface_descriptor(access.format()) else {
            tracing::debug!(target: "flui.gpu", format = ?access.format(), "no pipeline samples this surface format");
            return Err(ExternalTextureError::UnsupportedFormat {
                format: first.format(),
            }
            .into());
        };
        self.validate(&first, chroma.as_ref(), descriptor.color)?;
        if (first.width(), first.height()) != access.size() {
            return Err(ExternalTextureError::InvalidSize {
                width: first.width(),
                height: first.height(),
            }
            .into());
        }
        let imported_planes = Arc::new(build_imported_planes(first, chroma));
        let entry = self.allocate_from_planes(
            Arc::clone(&imported_planes),
            descriptor,
            Some(access.clone()),
        )?;
        if let Some(buffer) = access.buffer_key() {
            let cache_key = ImportCacheKey {
                texture_id: id.get(),
                buffer,
            };
            self.cache_imported_planes(
                cache_key,
                imported_planes,
                access.format(),
                surface_footprint_bytes(access.size(), access.format()),
            );
        }
        self.textures.insert(id.get(), entry);
        self.promote_owed_on_register(id);
        Ok(())
    }

    fn cache_imported_planes(
        &mut self,
        key: ImportCacheKey,
        planes: Arc<ImportedPlanes>,
        surface_format: SurfaceFormat,
        bytes: u64,
    ) {
        self.evict_cache_key(&key);
        while self.import_cache.len() >= MAX_CACHED_IMPORTS {
            let Some(oldest_key) = self
                .import_cache
                .iter()
                .min_by_key(|(_, entry)| {
                    (
                        entry.last_used.is_none(),
                        entry.last_used.unwrap_or_default(),
                    )
                })
                .map(|(k, _)| *k)
            else {
                break;
            };
            self.evict_cache_key(&oldest_key);
        }
        self.cached_bytes = self.cached_bytes.saturating_add(bytes);
        self.import_cache.insert(
            key,
            CachedSurfaceImport {
                planes,
                surface_format,
                bytes,
                last_used: None,
            },
        );
    }

    fn evict_cache_key(&mut self, key: &ImportCacheKey) -> u64 {
        let Some(removed) = self.import_cache.remove(key) else {
            return 0;
        };
        self.cached_bytes = self.cached_bytes.saturating_sub(removed.bytes);
        self.dropped.add(MemoryClass::Cache, removed.bytes);
        removed.bytes
    }

    fn evict_texture_cache(&mut self, texture_id: u64) {
        let keys: Vec<ImportCacheKey> = self
            .import_cache
            .keys()
            .copied()
            .filter(|key| key.texture_id == texture_id)
            .collect();
        for key in keys {
            self.evict_cache_key(&key);
        }
    }

    fn validate(
        &self,
        texture: &wgpu::Texture,
        chroma: Option<&wgpu::Texture>,
        color: ExternalColorEncoding,
    ) -> Result<()> {
        self.validate_plane(texture)?;
        let format = texture.format();
        let supported = match color {
            ExternalColorEncoding::EncodedSrgb => matches!(
                format,
                wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
            ),
            ExternalColorEncoding::Nv12(_) => matches!(
                format,
                wgpu::TextureFormat::R8Unorm | wgpu::TextureFormat::NV12
            ),
            ExternalColorEncoding::P010(_) => matches!(
                format,
                wgpu::TextureFormat::R16Unorm | wgpu::TextureFormat::P010
            ),
        };
        if !supported {
            return Err(ExternalTextureError::UnsupportedFormat { format }.into());
        }
        // Single multi-planar NV12 or P010 resource carries both planes in one texture.
        if matches!(
            format,
            wgpu::TextureFormat::NV12 | wgpu::TextureFormat::P010
        ) {
            if chroma.is_some() {
                return Err(ExternalTextureError::InvalidChromaPlane {
                    expected: None,
                    actual: chroma.map(|plane| (plane.width(), plane.height())),
                }
                .into());
            }
            return Ok(());
        }
        // 4:2:0 chroma: half the luma plane in each direction, rounded up.
        let expected_chroma_format = match color {
            ExternalColorEncoding::Nv12(_) => Some(wgpu::TextureFormat::Rg8Unorm),
            ExternalColorEncoding::P010(_) => Some(wgpu::TextureFormat::Rg16Unorm),
            ExternalColorEncoding::EncodedSrgb => None,
        };
        let expected = expected_chroma_format
            .map(|_| (texture.width().div_ceil(2), texture.height().div_ceil(2)));
        let actual = chroma.map(|plane| (plane.width(), plane.height()));
        let chroma_fits = match (expected, expected_chroma_format, chroma) {
            (None, None, None) => true,
            (Some(size), Some(chroma_fmt), Some(plane)) => {
                self.validate_plane(plane)?;
                plane.format() == chroma_fmt && (plane.width(), plane.height()) == size
            }
            _ => false,
        };
        if !chroma_fits {
            return Err(ExternalTextureError::InvalidChromaPlane { expected, actual }.into());
        }
        Ok(())
    }

    /// What every sampled plane must be: one mip-zero 2D layer, one sample,
    /// bindable, within the device's largest texture.
    fn validate_plane(&self, texture: &wgpu::Texture) -> Result<()> {
        let actual = texture.dimension();
        if actual != wgpu::TextureDimension::D2 {
            return Err(ExternalTextureError::InvalidDimension { actual }.into());
        }
        let size = texture.size();
        if size.depth_or_array_layers != 1 {
            return Err(ExternalTextureError::InvalidLayers {
                actual: size.depth_or_array_layers,
            }
            .into());
        }
        if texture.sample_count() != 1 {
            return Err(ExternalTextureError::InvalidSamples {
                actual: texture.sample_count(),
            }
            .into());
        }
        if size.width == 0
            || size.height == 0
            || size.width > self.max_dimension
            || size.height > self.max_dimension
        {
            return Err(ExternalTextureError::InvalidSize {
                width: size.width,
                height: size.height,
            }
            .into());
        }
        if !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(ExternalTextureError::MissingBindingUsage.into());
        }
        Ok(())
    }

    // Called only after validation. No default sRGB reinterpretation, layer-array
    // view or mip selection can silently contradict the admitted representation.
    fn allocate(
        &mut self,
        texture: wgpu::Texture,
        chroma: Option<wgpu::Texture>,
        descriptor: ExternalTextureDescriptor,
        access: Option<SurfaceAccess>,
    ) -> Result<ExternalTextureEntry> {
        let planes = Arc::new(build_imported_planes(texture, chroma));
        self.allocate_from_planes(planes, descriptor, access)
    }

    fn allocate_from_planes(
        &mut self,
        planes: Arc<ImportedPlanes>,
        descriptor: ExternalTextureDescriptor,
        access: Option<SurfaceAccess>,
    ) -> Result<ExternalTextureEntry> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(ExternalTextureError::GenerationExhausted)?;
        let lease = ExternalAllocationLease(Arc::new(ExternalAllocation {
            planes,
            descriptor,
            cpu_uploaded: false,
            _registry_owner: Arc::clone(&self.owner),
            _generation: generation,
            domain: self.domain.clone(),
            access,
        }));
        self.generation = generation;
        Ok(ExternalTextureEntry { lease })
    }

    /// Remove future lookups and evict cached surface imports for `id`;
    /// recorded/submitted leases remain alive.
    pub fn unregister(&mut self, id: TextureId) -> bool {
        self.evict_texture_cache(id.get());
        self.textures.remove(&id.get()).is_some()
    }
    /// Inspect immutable registered metadata.
    #[must_use]
    pub fn get(&self, id: TextureId) -> Option<&ExternalTextureEntry> {
        self.textures.get(&id.get())
    }
    /// Whether the logical ID is currently registered.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub fn contains(&self, id: TextureId) -> bool {
        self.textures.contains_key(&id.get())
    }
    /// Number of currently registered IDs.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub fn len(&self) -> usize {
        self.textures.len()
    }
    /// Whether no IDs are registered.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }
    /// Close all future lookups and evict cached surface imports without
    /// revoking recorded leases.
    #[cfg(all(test, feature = "testing"))]
    pub fn clear(&mut self) {
        self.textures.clear();
        if self.cached_bytes > 0 {
            self.dropped.add(MemoryClass::Cache, self.cached_bytes);
            self.cached_bytes = 0;
        }
        self.import_cache.clear();
    }
}

impl MemoryHolder for ExternalTextureRegistry {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        report.held(
            MemoryHolderKind::Images,
            MemoryClass::Cache,
            self.cached_bytes,
        );
        report.dropped(MemoryHolderKind::Images, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.current_tick = now;
        for entry in self.import_cache.values_mut() {
            if entry.last_used.is_none() {
                entry.last_used = Some(now);
            }
        }
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        self.import_cache
            .values()
            .filter_map(|entry| entry.last_used)
            .filter(|&tick| tick < now)
            .min()
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Cache || need == 0 || self.import_cache.is_empty() {
            return EvictionResult::default();
        }
        let mut candidates: Vec<(ImportCacheKey, DrawTick)> = self
            .import_cache
            .iter()
            .filter_map(|(key, entry)| {
                let tick = entry.last_used?;
                (tick < before).then_some((*key, tick))
            })
            .collect();
        candidates.sort_short_by_key(|(_, tick)| *tick);
        let mut freed = 0_u64;
        for (key, _) in candidates {
            if freed >= need {
                break;
            }
            freed = freed.saturating_add(self.evict_cache_key(&key));
        }
        EvictionResult { bytes: freed }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Cache).then_some(MAX_IMPORT_CACHE_AGE)
    }
}

fn surface_descriptor(format: SurfaceFormat) -> Option<ExternalTextureDescriptor> {
    let (alpha, color) = match format {
        SurfaceFormat::Rgba8(alpha) | SurfaceFormat::Bgra8(alpha) => (
            match alpha {
                SurfaceAlpha::Opaque => ExternalAlpha::Opaque,
                SurfaceAlpha::Premultiplied => ExternalAlpha::Premultiplied,
                SurfaceAlpha::Straight => ExternalAlpha::Straight,
            },
            ExternalColorEncoding::EncodedSrgb,
        ),
        SurfaceFormat::Nv12(color) => (ExternalAlpha::Opaque, ExternalColorEncoding::Nv12(color)),
        SurfaceFormat::P010(color) => (ExternalAlpha::Opaque, ExternalColorEncoding::P010(color)),
        _ => return None,
    };
    Some(ExternalTextureDescriptor::new(
        ExternalSampling::Linear,
        alpha,
        color,
    ))
}

fn surface_footprint_bytes((width, height): (u32, u32), format: SurfaceFormat) -> u64 {
    let w = u64::from(width);
    let h = u64::from(height);
    let cw = u64::from(width.div_ceil(2));
    let ch = u64::from(height.div_ceil(2));
    match format {
        SurfaceFormat::Nv12(_) => w * h + cw * ch * 2,
        SurfaceFormat::P010(_) => w * h * 2 + cw * ch * 4,
        // RGBA8, BGRA8, and any future packed 32-bit format.
        _ => w * h * 4,
    }
}

fn build_imported_planes(texture: wgpu::Texture, chroma: Option<wgpu::Texture>) -> ImportedPlanes {
    let size = (texture.width(), texture.height());
    let format = texture.format();
    let usage = texture.usage();
    let plane_view =
        |plane: &wgpu::Texture, view_format: wgpu::TextureFormat, aspect: wgpu::TextureAspect| {
            plane.create_view(&wgpu::TextureViewDescriptor {
                label: Some("FLUI validated external mip-zero view"),
                format: Some(view_format),
                dimension: Some(wgpu::TextureViewDimension::D2),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                aspect,
                base_mip_level: 0,
                mip_level_count: Some(1),
                base_array_layer: 0,
                array_layer_count: Some(1),
                swizzle: wgpu::TextureComponentSwizzle::default(),
            })
        };
    let (view, chroma) = if format == wgpu::TextureFormat::NV12 {
        let luma_view = plane_view(
            &texture,
            wgpu::TextureFormat::R8Unorm,
            wgpu::TextureAspect::Plane0,
        );
        let chroma_view = plane_view(
            &texture,
            wgpu::TextureFormat::Rg8Unorm,
            wgpu::TextureAspect::Plane1,
        );
        (luma_view, Some((None, chroma_view)))
    } else if format == wgpu::TextureFormat::P010 {
        let luma_view = plane_view(
            &texture,
            wgpu::TextureFormat::R16Unorm,
            wgpu::TextureAspect::Plane0,
        );
        let chroma_view = plane_view(
            &texture,
            wgpu::TextureFormat::Rg16Unorm,
            wgpu::TextureAspect::Plane1,
        );
        (luma_view, Some((None, chroma_view)))
    } else {
        let view = plane_view(&texture, texture.format(), wgpu::TextureAspect::All);
        let chroma = chroma.map(|plane| {
            let view = plane_view(&plane, plane.format(), wgpu::TextureAspect::All);
            (Some(plane), view)
        });
        (view, chroma)
    };
    ImportedPlanes {
        texture,
        view,
        chroma,
        size,
        format,
        usage,
    }
}

/// Smallest whole-pixel rect covering both non-empty inputs.
fn union_pixel_rects(a: Rect<i32>, b: Rect<i32>) -> Rect<i32> {
    Rect::from_min_max(
        Point::new(a.left().min(b.left()), a.top().min(b.top())),
        Point::new(a.right().max(b.right()), a.bottom().max(b.bottom())),
    )
}

/// Refuse a frame or a surface of a size no texture of a device whose
/// largest 2D texture side is `max_dimension` can hold.
fn check_frame_size(max_dimension: u32, (width, height): (u32, u32)) -> Result<()> {
    if width == 0 || height == 0 || width > max_dimension || height > max_dimension {
        return Err(ExternalTextureError::InvalidSize { width, height }.into());
    }
    Ok(())
}

/// A CPU frame's pixel bytes, in the format `Image::pixels` names, which the
/// caller checks; a frame of `KTX 2.0` blocks is refused.
fn frame_pixels(frame: &flui_painting::paint::Image) -> Result<&[u8]> {
    frame
        .content()
        .pixel_bytes()
        .ok_or_else(|| ExternalTextureError::Ktx2Frame.into())
}

/// A texture's newest image as a slot keeps it: a CPU frame to upload, or a
/// producer's surface to import.
#[derive(Clone, Debug)]
enum KeptFrame {
    Image(flui_painting::paint::Image),
    Surface(SurfaceAccess),
}

/// Why a kept frame did not become its texture's allocation.
enum PlacementFailure {
    Upload(crate::error::Error),
    Import(TextureId, SurfaceRefusal),
}

/// One presentation's external textures in a context that shares its device
/// and painter between presentations.
///
/// A frame reaches the device only when the slot is about to draw
/// ([`Self::prepare`]): `write_texture` holds staging memory until a queue
/// submission, and a hidden slot submits nothing, so a producer streaming into
/// it replaces one waiting image per texture instead of piling up uploads. A
/// surface waits the same way and is imported there, which writes nothing.
#[derive(Debug)]
pub(crate) struct KeptTextures {
    /// The allocations, `None` until the first draw and after the device
    /// they were on is replaced or a frame unwound with them lent.
    registry: Option<ExternalTextureRegistry>,
    /// What each texture's allocation holds, kept so a new device gets it
    /// back: an image is uploaded again, a surface imported again.
    drawn: FxHashMap<TextureId, KeptFrame>,
    /// The newest frame of each texture, not on the device yet.
    waiting: FxHashMap<TextureId, KeptFrame>,
    /// `(TextureId, SurfaceRefusal)` pairs already warned about on the current
    /// device, cleared on device rebuild so each refusal logs once per texture
    /// and device instead of spamming every frame.
    refused_logged: FxHashSet<(TextureId, SurfaceRefusal)>,
    /// What each slot that draws these textures is owed for those not registered yet, carried
    /// across a fresh registry or device rebuild until `registry` is allocated (ADR-0463 §3).
    pending_owed: FxHashMap<Option<SlotId>, SlotOwedBounds>,
    /// How a surface's memory becomes textures of the device.
    importer: import::SurfaceImporter,
    /// Number of refusal warnings emitted, for tests pinning once-per-device
    /// logging.
    #[cfg(test)]
    refusal_warnings_logged: usize,
    /// The fault the next waiting image's upload raises.
    #[cfg(test)]
    refusal: Option<flui_foundation::GpuFault>,
}

impl Default for KeptTextures {
    fn default() -> Self {
        Self {
            registry: None,
            drawn: FxHashMap::default(),
            waiting: FxHashMap::default(),
            refused_logged: FxHashSet::default(),
            pending_owed: FxHashMap::default(),
            importer: import::import_surface,
            #[cfg(test)]
            refusal_warnings_logged: 0,
            #[cfg(test)]
            refusal: None,
        }
    }
}

impl KeptTextures {
    /// Has the next waiting image's upload raise `fault`
    /// ([`ExternalTextureRegistry`]'s `refusal`).
    #[cfg(test)]
    pub(crate) fn refuse_next_upload(&mut self, fault: flui_foundation::GpuFault) {
        self.refusal = Some(fault);
    }

    /// Kept textures whose surfaces `importer` imports, in place of the
    /// platform's.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn importing_through(importer: import::SurfaceImporter) -> Self {
        Self {
            importer,
            ..Self::default()
        }
    }

    /// The newest image of each texture, the waiting one over the drawn one,
    /// for a slot of another context to be given: the images and the
    /// accesses are shared, not copied.
    pub(crate) fn newest(&self) -> flui_layer::TextureUpdates {
        let mut frames = Vec::new();
        let mut surfaces = Vec::new();
        let newest = self
            .drawn
            .iter()
            .filter(|(id, _)| !self.waiting.contains_key(id))
            .chain(self.waiting.iter());
        for (id, frame) in newest {
            match frame {
                KeptFrame::Image(image) => frames.push((*id, image.clone())),
                KeptFrame::Surface(access) => surfaces.push((*id, access.clone())),
            }
        }
        let mut updates = flui_layer::TextureUpdates::from_frames(frames);
        updates.surfaces = surfaces;
        updates
    }

    /// Keep each frame and surface of `updates` that a texture of `domain`'s
    /// device can hold as its texture's waiting image, and release the
    /// retired textures.
    ///
    /// # Errors
    /// The first frame or surface refused; the texture keeps its previous
    /// image, and every other frame and retirement is still applied.
    pub(crate) fn apply(
        &mut self,
        domain: &Arc<DeviceDomain>,
        updates: flui_layer::TextureUpdates,
    ) -> Result<()> {
        let flui_layer::TextureUpdates {
            frames,
            surfaces,
            retired,
            ..
        } = updates;
        for id in retired {
            self.drawn.remove(&id);
            self.waiting.remove(&id);
            self.refused_logged.retain(|(tid, _)| *tid != id);
            if let Some(registry) = &mut self.registry {
                registry.unregister(id);
            }
        }
        let max_dimension = domain.device().limits().max_texture_dimension_2d;
        let mut first_error = None;
        for (id, frame) in frames {
            let checked = check_frame_size(max_dimension, (frame.width(), frame.height()))
                .and_then(|()| frame_pixels(&frame).map(|_| ()));
            match checked {
                Ok(()) => {
                    self.waiting.insert(id, KeptFrame::Image(frame));
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        for (id, access) in surfaces {
            match check_frame_size(max_dimension, access.size()) {
                Ok(()) => {
                    self.waiting.insert(id, KeptFrame::Surface(access));
                }
                Err(error) => {
                    access.refuse_on(domain.id(), SurfaceRefusal::Size);
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    fn is_on(&self, domain: &Arc<DeviceDomain>) -> bool {
        self.registry
            .as_ref()
            .is_some_and(|registry| registry.is_on(domain))
    }

    /// Whether [`Self::prepare`] would write to `domain`'s queue: a waiting
    /// image is to be uploaded, or a drawn one again on a device that does
    /// not hold it. A surface is imported without a write.
    pub(crate) fn has_pending_writes(&self, domain: &Arc<DeviceDomain>) -> bool {
        let images = |kept: &FxHashMap<TextureId, KeptFrame>| {
            kept.values()
                .any(|frame| matches!(frame, KeptFrame::Image(_)))
        };
        images(&self.waiting) || (!self.is_on(domain) && images(&self.drawn))
    }

    /// Stores owed missing-texture bounds recorded while this slot had no
    /// registry of its own yet (ADR-0463 §3).
    pub(crate) fn set_owed_bounds(&mut self, slot: SlotId, owed: SlotOwedBounds) {
        if let Some(registry) = self.registry.as_mut() {
            registry.restore_slot_owed(Some(slot), owed);
        } else {
            self.pending_owed.entry(Some(slot)).or_default().merge(owed);
        }
    }

    /// Drains bounds whose previously missing textures have now registered
    /// for `slot`.
    pub(crate) fn drain_owed_damage(&mut self, slot: SlotId) -> Vec<Rect<i32>> {
        self.registry
            .as_mut()
            .map_or_else(Vec::new, |registry| registry.drain_owed_damage(Some(slot)))
    }

    /// Put the textures on `domain`'s device for a draw, and answer whether
    /// it wrote to the queue, which the draw's submission, or a flush when
    /// the draw submits nothing, then carries.
    ///
    /// Allocations on no device or another one are made again from what was
    /// drawn; then each waiting image is uploaded and each waiting surface
    /// imported. One the device refuses (a frame past a new device's texture
    /// limit, a surface it cannot import) leaves its texture's previous
    /// image, reported as a warning, and a refused surface ends with its
    /// refusal.
    pub(crate) fn prepare(&mut self, domain: &Arc<DeviceDomain>) -> bool {
        let fresh = !self.is_on(domain);
        if !fresh && self.waiting.is_empty() {
            return false;
        }
        let Self {
            registry,
            drawn,
            waiting,
            refused_logged,
            pending_owed,
            importer,
            #[cfg(test)]
            refusal_warnings_logged,
            #[cfg(test)]
            refusal,
        } = self;
        let mut wrote = false;
        let mut place = |registry: &mut ExternalTextureRegistry,
                         id: TextureId,
                         frame: &KeptFrame| {
            match frame {
                KeptFrame::Image(image) => {
                    wrote = true;
                    registry
                        .upload(domain, id, image)
                        .map_err(PlacementFailure::Upload)
                }
                KeptFrame::Surface(access) => registry
                    .import(domain, id, access, *importer)
                    .map_err(|refusal| PlacementFailure::Import(id, refusal)),
            }
        };
        let mut refused = Vec::new();
        if fresh {
            refused_logged.clear();
            // Installed only once whole, so a panic part way leaves the next
            // draw to start again without losing `pending_owed`.
            let mut made = ExternalTextureRegistry::new(domain);
            drawn.retain(|id, frame| match place(&mut made, *id, frame) {
                Ok(()) => true,
                Err(error) => {
                    refused.push(error);
                    false
                }
            });
            *registry = Some(made);
        }
        let registry = registry
            .as_mut()
            .expect("BUG: the registry is on this device, made above if it was not");
        for (slot, owed) in pending_owed.drain() {
            registry.restore_slot_owed(slot, owed);
        }
        #[cfg(test)]
        {
            registry.refusal = refusal.take();
        }
        let ids: Vec<TextureId> = waiting.keys().copied().collect();
        for id in ids {
            let Some(frame) = waiting.get(&id) else {
                continue;
            };
            // Taken off the waiting list only once placed or refused, so a
            // panic in the upload or the import leaves it for the next draw.
            let placed = place(registry, id, frame);
            let frame = waiting
                .remove(&id)
                .expect("BUG: the waiting image was read above");
            match placed {
                Ok(()) => {
                    refused_logged.retain(|(tid, _)| *tid != id);
                    drawn.insert(id, frame);
                }
                Err(error) => refused.push(error),
            }
        }
        for error in refused {
            match error {
                PlacementFailure::Upload(error) => {
                    tracing::warn!(target: "flui.gpu", %error, "external texture upload refused a frame; the texture keeps its previous image");
                }
                PlacementFailure::Import(id, refusal) => {
                    if refused_logged.insert((id, refusal)) {
                        #[cfg(test)]
                        {
                            *refusal_warnings_logged += 1;
                        }
                        tracing::warn!(target: "flui.gpu", texture_id = id.get(), %refusal, "an external surface was not imported; the texture keeps its previous image");
                    } else {
                        tracing::debug!(target: "flui.gpu", texture_id = id.get(), %refusal, "an external surface was not imported (already warned on this device)");
                    }
                }
            }
        }
        wrote
    }

    /// The allocations on `domain`'s device, taken out for one frame after
    /// [`Self::prepare`]: until [`Self::take_back`] returns them, the next
    /// prepare makes them again from the drawn images, so a frame that never
    /// returns them costs a re-upload, not the textures.
    pub(crate) fn lend(&mut self, domain: &Arc<DeviceDomain>) -> ExternalTextureRegistry {
        let registry = self
            .registry
            .take()
            .expect("BUG: textures are prepared on the device before they are lent");
        debug_assert!(
            registry.is_on(domain),
            "BUG: textures are prepared on this device before they are lent"
        );
        registry
    }

    /// Return the allocations [`Self::lend`] took out.
    pub(crate) fn take_back(&mut self, registry: ExternalTextureRegistry) {
        self.registry = Some(registry);
    }

    /// Let go of the allocations, kept on a device being replaced; the
    /// images and any pending owed bounds stay for the next device.
    pub(crate) fn leave_device(&mut self) {
        if let Some(mut registry) = self.registry.take() {
            for (slot, owed) in registry.owed_bounds.drain() {
                self.pending_owed.entry(slot).or_default().merge(owed);
            }
        }
        self.refused_logged.clear();
    }

    /// Forget what `slot`, which drew these textures and is detached, is owed.
    pub(crate) fn forget_slot(&mut self, slot: SlotId) {
        self.pending_owed.remove(&Some(slot));
        if let Some(registry) = self.registry.as_mut() {
            registry.remove_slot(slot);
        }
    }

    /// How many textures have an image waiting for the device.
    #[cfg(test)]
    pub(crate) fn pending_count(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    /// A frame of a new size whose allocation the registry refuses leaves the
    /// previous image registered, as the kept images still hold it.
    ///
    /// Red-check: unregister the previous allocation before registering the
    /// new one, without putting it back on a refusal, and the texture is gone.
    /// ```diff
    /// src/resources/external_textures.rs
    /// -                self.textures.insert(id.get(), previous);
    /// ```
    #[test]
    fn a_refused_resize_keeps_the_previous_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_refused_resize_keeps_the_previous_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let mut registry = ExternalTextureRegistry::new(&domain);
        let id = TextureId::new(1);
        let red = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        registry
            .upload(&domain, id, &red)
            .expect("the first frame is accepted");
        registry.generation = u64::MAX;

        let larger = flui_painting::paint::Image::from_rgba8(4, 4, [0, 0, 255, 255].repeat(16));
        assert!(
            registry.upload(&domain, id, &larger).is_err(),
            "no generation is left for the new allocation"
        );
        assert_eq!(
            registry.get(id).map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the previous image stays registered"
        );
    }

    /// A float frame is refused before any allocation with a typed error, and the
    /// image already registered stays.
    #[test]
    fn a_float_frame_is_refused_and_keeps_the_previous_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_float_frame_is_refused_and_keeps_the_previous_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let mut registry = ExternalTextureRegistry::new(&domain);
        let id = TextureId::new(1);
        let red = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        registry
            .upload(&domain, id, &red)
            .expect("the first frame is accepted");

        // A 4x4 frame of half-float white: 0x3C00 is 1.0.
        let white: Vec<u8> = [0x00, 0x3C].repeat(4 * 16);
        let wide = flui_painting::paint::Image::try_from_pixels(
            4,
            4,
            white,
            flui_painting::paint::ImagePixels::Rgba16Float,
        )
        .expect("finite half floats");
        let refused = registry.upload(&domain, id, &wide);
        assert!(
            matches!(
                refused,
                Err(crate::error::Error::ExternalTexture(
                    ExternalTextureError::UnsupportedFormat {
                        format: wgpu::TextureFormat::Rgba16Float
                    }
                ))
            ),
            "{refused:?}"
        );
        assert_eq!(
            registry.get(id).map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the previous image stays registered"
        );
    }

    /// A waiting frame the device refuses at upload leaves its texture the
    /// image it drew before, in the allocation and in the image kept for the
    /// next device.
    ///
    /// Red-check: keep the refused frame as the drawn image and the next
    /// device draws an image this one never showed.
    /// ```diff
    /// src/resources/external_textures.rs
    /// -                Err(error) => refused.push(error),
    /// +                Err(error) => {
    /// +                    drawn.insert(id, frame);
    /// +                    refused.push(error);
    /// +                }
    /// ```
    #[test]
    fn a_waiting_frame_refused_at_upload_leaves_the_drawn_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_waiting_frame_refused_at_upload_leaves_the_drawn_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::default();
        let updates = |side: u32| {
            flui_layer::TextureUpdates::from_frames(vec![(
                id,
                flui_painting::paint::Image::from_rgba8(
                    side,
                    side,
                    [255, 0, 0, 255].repeat((side * side) as usize),
                ),
            )])
        };
        kept.apply(&domain, updates(2)).expect("the frame fits");
        assert!(kept.prepare(&domain), "the waiting image is uploaded");
        kept.registry
            .as_mut()
            .expect("prepared on the device")
            .generation = u64::MAX;

        kept.apply(&domain, updates(4)).expect("the frame fits");
        assert!(kept.prepare(&domain));
        assert_eq!(
            kept.pending_count(),
            0,
            "a refused frame does not wait again"
        );
        assert_eq!(
            kept.registry
                .as_ref()
                .and_then(|registry| registry.get(id))
                .map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the allocation keeps the drawn image"
        );
        assert_eq!(
            kept.drawn.get(&id).map(drawn_size),
            Some((2, 2)),
            "the image kept for the next device is the drawn one"
        );
    }

    /// A frame of `KTX2` blocks is refused when it is kept, as a frame of the
    /// wrong size is: an external texture's upload takes RGBA8 pixels only,
    /// and the texture keeps the frame it had.
    ///
    /// Red-check: keep the frame and its upload reads pixels it does not have.
    /// ```diff
    /// src/resources/external_textures.rs
    /// -            let checked = check_frame_size(max_dimension, (frame.width(), frame.height()))
    /// -                .and_then(|()| frame_pixels(&frame).map(|_| ()));
    /// +            let checked = check_frame_size(max_dimension, (frame.width(), frame.height()));
    /// ```
    #[cfg(feature = "testing")]
    #[test]
    fn a_ktx2_frame_is_refused_as_an_external_texture() {
        use flui_painting::paint::{Image, Ktx2Format, Ktx2Image};

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::default();
        let pixels = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, pixels)]),
        )
        .expect("a frame of pixels is kept");

        let container = Ktx2Image::encode(Ktx2Format::Rgba8Unorm, 1, 1, &[[0_u8, 0, 255, 255]])
            .expect("one level encodes");
        let blocks = Image::from_ktx2_bytes(&container).expect("the container parses");
        let refused = kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, blocks)]),
        );
        assert!(
            matches!(
                refused,
                Err(crate::error::Error::ExternalTexture(
                    ExternalTextureError::Ktx2Frame
                ))
            ),
            "{refused:?}"
        );
        let Some(KeptFrame::Image(waiting)) = kept.waiting.get(&id) else {
            panic!("the frame of pixels still waits");
        };
        assert_eq!(
            waiting.content().pixel_bytes(),
            Some(&[255_u8, 0, 0, 255][..])
        );
    }

    fn drawn_size(frame: &KeptFrame) -> (u32, u32) {
        match frame {
            KeptFrame::Image(image) => (image.width(), image.height()),
            KeptFrame::Surface(access) => access.size(),
        }
    }

    type Ends = Arc<flui_foundation::sync::CrossThreadMutex<Vec<flui_layer::SurfaceEnd>>>;

    /// An opaque RGBA surface of `side` over no memory, whose end `ends`
    /// records.
    fn surface(side: u32, ends: &Ends) -> SurfaceAccess {
        let log = Arc::clone(ends);
        SurfaceAccess::begin(
            flui_layer::ExternalSurface::new(
                (side, side),
                SurfaceFormat::Rgba8(SurfaceAlpha::Opaque),
                flui_layer::SurfaceMemory::Unbacked,
            )
            .ended(move |end| log.lock().push(end)),
        )
    }

    fn surface_update(id: TextureId, access: SurfaceAccess) -> flui_layer::TextureUpdates {
        let mut updates = flui_layer::TextureUpdates::default();
        updates.surfaces.push((id, access));
        updates
    }

    /// A stream of surfaces reaches the device with no queue write: each
    /// frame's surface replaces the texture's allocation by an import, the
    /// slot owes the frame no upload and no flush, and the surface it
    /// replaced ends once nothing reads it. A CPU frame of the same texture
    /// is the control: it is an upload.
    ///
    /// Fails if a surface is routed through the upload path, or if the slot
    /// reports a write for an import.
    #[test]
    fn a_stream_of_surfaces_writes_nothing_to_the_queue() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_stream_of_surfaces_writes_nothing_to_the_queue",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();
        for frame in 0..3_u32 {
            kept.apply(&domain, surface_update(id, surface(4 + frame, &ends)))
                .expect("the surface fits");
            assert!(
                !kept.has_pending_writes(&domain),
                "frame {frame}: a waiting surface owes no upload"
            );
            assert!(
                !kept.prepare(&domain),
                "frame {frame}: the import wrote nothing to the queue"
            );
            assert_eq!(kept.pending_count(), 0);
            assert_eq!(
                kept.registry
                    .as_ref()
                    .and_then(|registry| registry.get(id))
                    .map(ExternalTextureEntry::size),
                Some((4 + frame, 4 + frame)),
                "frame {frame}: the texture shows the newest surface"
            );
            assert_eq!(
                *ends.lock(),
                vec![flui_layer::SurfaceEnd::Sampled; frame as usize],
                "frame {frame}: each replaced surface ended, the shown one is held"
            );
        }

        let image = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, image)]),
        )
        .expect("the frame fits");
        assert!(kept.has_pending_writes(&domain));
        assert!(kept.prepare(&domain), "a CPU frame is an upload");
        assert_eq!(ends.lock().len(), 3, "the image replaced the last surface");
    }

    /// A surface still waiting when a newer one arrives was never taken by a
    /// device and ends unused; one waiting when its texture is retired ends
    /// the same way.
    #[test]
    fn a_waiting_surface_replaced_or_retired_ends_unused() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_waiting_surface_replaced_or_retired_ends_unused",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();
        kept.apply(&domain, surface_update(id, surface(4, &ends)))
            .expect("the surface fits");
        kept.apply(&domain, surface_update(id, surface(4, &ends)))
            .expect("the surface fits");
        assert_eq!(*ends.lock(), [flui_layer::SurfaceEnd::Unused]);

        let mut retire = flui_layer::TextureUpdates::default();
        retire.retired.push(id);
        kept.apply(&domain, retire).expect("a retirement applies");
        assert_eq!(*ends.lock(), [flui_layer::SurfaceEnd::Unused; 2]);
        assert!(!kept.prepare(&domain), "nothing is left to place");
    }

    /// A device that replaces the slot's device imports the surface each
    /// texture shows again, with no queue write, and the surface stays lent
    /// while the slot shows it. A device that cannot import it leaves the
    /// texture without an image, and the surface ends once nothing holds it.
    ///
    /// Fails if the slot drops the access at its first import, if the new
    /// device's registry is made without the surface, or if a surface no
    /// device shows stays held.
    #[test]
    fn a_new_device_imports_the_drawn_surface_again() {
        let name = "a_new_device_imports_the_drawn_surface_again";
        let (Some(first), Some(second)) = (
            crate::tests::support::try_test_device_and_queue(name),
            crate::tests::support::try_test_device_and_queue(name),
        ) else {
            return;
        };
        let first = DeviceDomain::new(first.0, first.1);
        let second = DeviceDomain::new(second.0, second.1);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();
        kept.apply(&first, surface_update(id, surface(4, &ends)))
            .expect("the surface fits");
        assert!(!kept.prepare(&first));

        assert!(
            !kept.has_pending_writes(&second),
            "a surface is owed no upload on a new device"
        );
        assert!(!kept.prepare(&second), "the second import wrote nothing");
        let on_second = kept
            .registry
            .as_ref()
            .and_then(|registry| registry.get(id))
            .map(|entry| (entry.size(), entry.lease().is_for_domain(&second)));
        assert_eq!(on_second, Some(((4, 4), true)));
        assert_eq!(ends.lock().len(), 0, "the slot still shows the surface");

        // Back on the first device, which now has the platform's import: no
        // backend imports memory that is not there.
        kept.importer = import::import_surface;
        assert!(!kept.prepare(&first));
        assert!(
            kept.registry
                .as_ref()
                .is_some_and(|registry| registry.get(id).is_none()),
            "a surface the device refuses leaves no allocation"
        );
        assert_eq!(kept.drawn.len(), 0);
        assert_eq!(
            *ends.lock(),
            [flui_layer::SurfaceEnd::Refused(SurfaceRefusal::Unsupported)],
            "a re-import refusal on a replacement device reaches the producer"
        );
    }

    /// A surface the device cannot import is refused with its reason, costs
    /// the frame nothing, and leaves the texture the image it drew before,
    /// in the allocation and in what is kept for the next device. The same
    /// holds for one whose size no texture of the device has, refused before
    /// it waits.
    ///
    /// Fails if a refused surface replaces the drawn image or stays waiting.
    #[test]
    fn a_surface_the_device_cannot_import_leaves_the_drawn_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_surface_the_device_cannot_import_leaves_the_drawn_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        // The platform's import: no backend imports memory that is not there.
        let mut kept = KeptTextures::default();
        let image = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, image)]),
        )
        .expect("the frame fits");
        assert!(kept.prepare(&domain));

        let ends = Ends::default();
        kept.apply(&domain, surface_update(id, surface(4, &ends)))
            .expect("the surface's size fits");
        assert!(!kept.prepare(&domain), "a refused import writes nothing");
        assert_eq!(
            *ends.lock(),
            [flui_layer::SurfaceEnd::Refused(SurfaceRefusal::Unsupported)]
        );
        assert_eq!(
            kept.pending_count(),
            0,
            "a refused surface does not wait again"
        );
        assert_eq!(
            kept.registry
                .as_ref()
                .and_then(|registry| registry.get(id))
                .map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the allocation keeps the drawn image"
        );
        assert_eq!(kept.drawn.get(&id).map(drawn_size), Some((2, 2)));

        let too_large = domain.device().limits().max_texture_dimension_2d + 1;
        assert!(
            kept.apply(&domain, surface_update(id, surface(too_large, &ends)))
                .is_err(),
            "a surface past the device's largest texture is refused"
        );
        assert_eq!(
            ends.lock().last(),
            Some(&flui_layer::SurfaceEnd::Refused(SurfaceRefusal::Size))
        );
        assert_eq!(kept.pending_count(), 0);
    }

    /// A descriptor that is not a DMA-BUF never becomes a texture: a device
    /// without the import refuses the surface as unsupported, and one with it
    /// hands the descriptor to the driver, which refuses it. The texels of a
    /// real DMA-BUF sampled in place are owed to a run with a producer of
    /// one (VA-API, V4L2 or udmabuf), which this host does not have.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_descriptor_that_is_no_dma_buf_is_refused_by_the_device() {
        use flui_layer::{DmaBuf, DmaBufPlane, SurfaceEnd, SurfaceMemory};
        let Some((device, _queue)) = crate::tests::support::try_test_device_and_queue(
            "a_descriptor_that_is_no_dma_buf_is_refused_by_the_device",
        ) else {
            return;
        };
        let plane = |stride: u32| DmaBufPlane {
            fd: std::os::fd::OwnedFd::from(
                std::fs::File::open("/dev/null").expect("the null device opens"),
            ),
            offset: 0,
            stride,
        };
        let can_import = import::imports_dma_buf(&device);
        let refusal_of = |format: SurfaceFormat, planes: Vec<DmaBufPlane>| {
            let ends = Ends::default();
            let log = Arc::clone(&ends);
            // SAFETY: the null device breaks the promise, which is the case under
            // test: it has no memory, and a driver that is handed it answers that
            // it is no DMA-BUF (`vkGetMemoryFdPropertiesKHR`) before an image is
            // bound.
            #[expect(unsafe_code, reason = "a producer's promise, broken here on purpose")]
            let buffer = unsafe { DmaBuf::new(0, planes) };
            let access = SurfaceAccess::begin(
                flui_layer::ExternalSurface::new((8, 8), format, SurfaceMemory::DmaBuf(buffer))
                    .ended(move |end| log.lock().push(end)),
            );
            let refused = import::import_surface(&device, &access)
                .expect_err("the null device is no DMA-BUF");
            access.refuse(refused);
            drop(access);
            assert_eq!(*ends.lock(), [SurfaceEnd::Refused(refused)]);
            refused
        };
        let nv12 = SurfaceFormat::Nv12(YuvColor::new(
            flui_layer::YuvMatrix::Bt709,
            flui_layer::YuvRange::Limited,
        ));
        let whole = if can_import {
            SurfaceRefusal::Driver
        } else {
            SurfaceRefusal::Unsupported
        };
        assert_eq!(refusal_of(nv12, vec![plane(8), plane(8)]), whole);
        assert_eq!(
            refusal_of(
                SurfaceFormat::Bgra8(SurfaceAlpha::Premultiplied),
                vec![plane(32)]
            ),
            whole
        );
        if can_import {
            // The layout is checked before the driver sees a descriptor.
            assert_eq!(refusal_of(nv12, vec![plane(8)]), SurfaceRefusal::Layout);
            assert_eq!(
                refusal_of(SurfaceFormat::Rgba8(SurfaceAlpha::Opaque), vec![plane(31)]),
                SurfaceRefusal::Layout,
                "a row of eight RGBA texels is 32 bytes"
            );
        }
    }

    /// A Windows NT handle that is not a DXGI shared surface never becomes a
    /// texture: zero or oversized dimensions refuse `Size`, a non-DX12 device
    /// refuses `Unsupported`, and a DX12 device hands the handle to D3D12,
    /// which refuses `Driver`.
    #[cfg(windows)]
    #[test]
    fn a_handle_that_is_no_dxgi_surface_is_refused_by_the_device() {
        use flui_layer::{DxgiSharedHandle, SurfaceEnd, SurfaceMemory};
        let Some((device, _queue)) = crate::tests::support::try_test_device_and_queue(
            "a_handle_that_is_no_dxgi_surface_is_refused_by_the_device",
        ) else {
            return;
        };
        let refusal_of = |size: (u32, u32), format: SurfaceFormat| {
            let ends = Ends::default();
            let log = Arc::clone(&ends);
            let file = std::fs::File::open("NUL").expect("the NUL device opens");
            let handle = std::os::windows::io::OwnedHandle::from(file);
            let access = SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    size,
                    format,
                    SurfaceMemory::DxgiSharedHandle(DxgiSharedHandle::new(handle)),
                )
                .ended(move |end| log.lock().push(end)),
            );
            let refused = import::import_surface(&device, &access)
                .expect_err("the NUL device is no DXGI shared surface");
            access.refuse(refused);
            drop(access);
            assert_eq!(*ends.lock(), [SurfaceEnd::Refused(refused)]);
            refused
        };
        let rgba = SurfaceFormat::Rgba8(SurfaceAlpha::Opaque);
        let bgra = SurfaceFormat::Bgra8(SurfaceAlpha::Premultiplied);
        let max_dim = device.limits().max_texture_dimension_2d;
        assert_eq!(refusal_of((0, 8), rgba), SurfaceRefusal::Size);
        assert_eq!(refusal_of((max_dim + 1, 8), rgba), SurfaceRefusal::Size);

        let is_dx12 = device.adapter_info().backend == wgpu::Backend::Dx12;
        let expected = if is_dx12 {
            SurfaceRefusal::Driver
        } else {
            SurfaceRefusal::Unsupported
        };
        assert_eq!(refusal_of((8, 8), rgba), expected);
        assert_eq!(refusal_of((8, 8), bgra), expected);
    }

    /// An Apple Mach port that names no `IOSurface` never becomes a texture:
    /// zero or oversized dimensions refuse `Size`, a non-Metal device refuses
    /// `Unsupported`, and a Metal device refuses `Driver`.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_mach_port_that_is_no_io_surface_is_refused_by_the_device() {
        use flui_layer::{IoSurface, SurfaceEnd, SurfaceMemory};
        let Some((device, _queue)) = crate::tests::support::try_test_device_and_queue(
            "a_mach_port_that_is_no_io_surface_is_refused_by_the_device",
        ) else {
            return;
        };
        let refusal_of = |size: (u32, u32), format: SurfaceFormat| {
            let ends = Ends::default();
            let log = Arc::clone(&ends);
            let access = SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    size,
                    format,
                    SurfaceMemory::IoSurface(IoSurface::from_mach_port(0)),
                )
                .ended(move |end| log.lock().push(end)),
            );
            let refused =
                import::import_surface(&device, &access).expect_err("port zero is no IOSurface");
            access.refuse(refused);
            drop(access);
            assert_eq!(*ends.lock(), [SurfaceEnd::Refused(refused)]);
            refused
        };
        let rgba = SurfaceFormat::Rgba8(SurfaceAlpha::Opaque);
        let max_dim = device.limits().max_texture_dimension_2d;
        assert_eq!(refusal_of((0, 8), rgba), SurfaceRefusal::Size);
        assert_eq!(refusal_of((max_dim + 1, 8), rgba), SurfaceRefusal::Size);
        let is_metal = device.adapter_info().backend == wgpu::Backend::Metal;
        let expected = if is_metal {
            SurfaceRefusal::Driver
        } else {
            SurfaceRefusal::Unsupported
        };
        assert_eq!(refusal_of((8, 8), rgba), expected);
    }

    /// Surfaces tagged with `(buffer_id, generation)` reuse their imported GPU
    /// planes across buffer-pool cycles without calling the importer again,
    /// still fire `SurfaceEnd::Sampled` for every replaced frame, miss when
    /// `generation` advances, stay bounded by `MAX_CACHED_IMPORTS`, age out
    /// through `MemoryHolder`, and evict on texture retirement and device
    /// rebuild.
    #[test]
    fn cached_imports_reuse_planes_across_buffer_pool_cycles() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "cached_imports_reuse_planes_across_buffer_pool_cycles",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(10);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();

        let keyed_surface = |buf: u64, generation: u64, ends: &Ends| {
            let log = Arc::clone(ends);
            SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    (64, 64),
                    SurfaceFormat::Nv12(YuvColor::new(
                        flui_layer::YuvMatrix::Bt709,
                        flui_layer::YuvRange::Limited,
                    )),
                    flui_layer::SurfaceMemory::Unbacked,
                )
                .with_buffer_key(SurfaceBufferKey::new(buf, generation))
                .ended(move |end| log.lock().push(end)),
            )
        };

        // Cycle a 4-buffer decoder pool for 12 frames (3 full rotations).
        for frame in 0..12_u64 {
            let buf = frame % 4;
            kept.apply(&domain, surface_update(id, keyed_surface(buf, 1, &ends)))
                .expect("surface fits");
            assert!(!kept.prepare(&domain), "import writes nothing to the queue");
        }
        let registry = kept.registry.as_ref().expect("prepared");
        assert_eq!(registry.cache_misses, 4, "each pool buffer imported once");
        assert_eq!(registry.cache_hits, 8, "subsequent cycles hit the cache");
        assert_eq!(registry.import_cache.len(), 4);
        assert_eq!(
            ends.lock().len(),
            11,
            "every replaced frame ended Sampled; cache does not pin SurfaceAccess"
        );
        assert!(
            ends.lock()
                .iter()
                .all(|end| *end == flui_layer::SurfaceEnd::Sampled)
        );

        // Bumping generation forces a fresh import for buffer 0.
        kept.apply(&domain, surface_update(id, keyed_surface(0, 2, &ends)))
            .expect("surface fits");
        assert!(!kept.prepare(&domain));
        assert_eq!(kept.registry.as_ref().expect("prepared").cache_misses, 5);

        // MemoryHolder aging evicts entries unused past MAX_IMPORT_CACHE_AGE.
        {
            let registry = kept.registry.as_mut().expect("prepared");
            // Stamp pending entries on draw 1, then advance past MAX_IMPORT_CACHE_AGE.
            registry.begin_draw(DrawTick::from_count(1));
            let aged_tick = DrawTick::from_count(MAX_IMPORT_CACHE_AGE + 10);
            registry.begin_draw(aged_tick);
            assert!(registry.oldest(MemoryClass::Cache, aged_tick).is_some());
            let eviction_result = registry.evict_oldest(
                MemoryClass::Cache,
                aged_tick.before(MAX_IMPORT_CACHE_AGE),
                u64::MAX,
            );
            assert!(eviction_result.bytes > 0, "aged imports are evicted");
            assert!(registry.import_cache.is_empty());
            assert_eq!(registry.cached_bytes, 0);
            assert!(registry.dropped.total() > 0);
        }

        // Capacity cap holds at MAX_CACHED_IMPORTS.
        for buf in 0..(MAX_CACHED_IMPORTS as u64 + 8) {
            kept.apply(&domain, surface_update(id, keyed_surface(buf, 1, &ends)))
                .expect("surface fits");
            assert!(!kept.prepare(&domain));
        }
        assert!(
            kept.registry.as_ref().expect("prepared").import_cache.len() <= MAX_CACHED_IMPORTS,
            "import cache stays bounded"
        );

        // Retiring the texture evicts its cached imports.
        let mut retire = flui_layer::TextureUpdates::default();
        retire.retired.push(id);
        kept.apply(&domain, retire).expect("retire");
        let registry = kept.registry.as_ref().expect("prepared");
        assert!(registry.import_cache.is_empty());
        assert_eq!(registry.cached_bytes, 0);
    }

    /// A refusal logs `tracing::warn!` once per `(TextureId, SurfaceRefusal)`
    /// on a device, does not spam subsequent frames, and resets cleanly when
    /// the slot moves to a replacement device.
    #[test]
    fn refusal_warning_logs_once_per_texture_and_device_and_resets_on_rebuild() {
        let name = "refusal_warning_logs_once_per_texture_and_device_and_resets_on_rebuild";
        let (Some(first), Some(second)) = (
            crate::tests::support::try_test_device_and_queue(name),
            crate::tests::support::try_test_device_and_queue(name),
        ) else {
            return;
        };
        let first = DeviceDomain::new(first.0, first.1);
        let second = DeviceDomain::new(second.0, second.1);
        let id = TextureId::new(11);
        let mut kept = KeptTextures::default();
        let ends = Ends::default();

        for _ in 0..5 {
            kept.apply(&first, surface_update(id, surface(4, &ends)))
                .expect("size fits");
            assert!(!kept.prepare(&first));
        }
        assert_eq!(
            kept.refusal_warnings_logged, 1,
            "five refused frames on one device log one warning"
        );
        assert_eq!(
            *ends.lock(),
            vec![flui_layer::SurfaceEnd::Refused(SurfaceRefusal::Unsupported); 5]
        );

        // Moving to a replacement device resets the per-device refusal set.
        kept.apply(&second, surface_update(id, surface(4, &ends)))
            .expect("size fits");
        assert!(!kept.prepare(&second));
        assert_eq!(
            kept.refusal_warnings_logged, 2,
            "a replacement device logs the refusal once again"
        );
        kept.apply(&second, surface_update(id, surface(4, &ends)))
            .expect("size fits");
        assert!(!kept.prepare(&second));
        assert_eq!(
            kept.refusal_warnings_logged, 2,
            "a second refusal on the replacement device does not re-warn"
        );
    }

    /// 4K60 NV12 cached import-hit timing: cycling a 4-buffer 3840x2160 NV12
    /// pool for 60 frames after warm-up performs zero re-imports and averages
    /// well under 1 ms per frame.
    #[test]
    fn cached_4k60_import_hits_stay_sub_millisecond() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "cached_4k60_import_hits_stay_sub_millisecond",
        ) else {
            return;
        };
        if device.limits().max_texture_dimension_2d < 3840 {
            return;
        }
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(12);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let nv12 = SurfaceFormat::Nv12(YuvColor::new(
            flui_layer::YuvMatrix::Bt709,
            flui_layer::YuvRange::Limited,
        ));
        let make = |buf: u64| {
            SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    (3840, 2160),
                    nv12,
                    flui_layer::SurfaceMemory::Unbacked,
                )
                .with_buffer_key(SurfaceBufferKey::new(buf, 1)),
            )
        };

        // Warm 4 pool buffers.
        for buf in 0..4_u64 {
            kept.apply(&domain, surface_update(id, make(buf)))
                .expect("4K fits");
            assert!(!kept.prepare(&domain));
        }
        let start = web_time::Instant::now();
        for frame in 0..60_u64 {
            kept.apply(&domain, surface_update(id, make(frame % 4)))
                .expect("4K fits");
            assert!(!kept.prepare(&domain));
        }
        let elapsed = start.elapsed();
        let registry = kept.registry.as_ref().expect("prepared");
        assert_eq!(registry.cache_misses, 4, "zero re-imports during 4K60 run");
        assert_eq!(registry.cache_hits, 60, "every 4K60 frame hit the cache");
        let per_frame = elapsed / 60;
        assert!(
            per_frame < std::time::Duration::from_millis(1),
            "cached 4K60 import hit took {per_frame:?}/frame (total {elapsed:?} for 60 frames), exceeding 1 ms bar"
        );
    }

    /// A slot created after more than `MAX_IMPORT_CACHE_AGE` draws keeps its
    /// frame-1 cached import alive through the draw's memory pass, and an
    /// import touched in `prepare()` before `begin_draw(now)` is never evicted
    /// during that same draw even under zero budget.
    #[test]
    fn prepared_imports_are_stamped_on_begin_draw_and_survive_same_frame_memory_pass() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "prepared_imports_are_stamped_on_begin_draw_and_survive_same_frame_memory_pass",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(13);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let keyed = |buf: u64| {
            SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    (64, 64),
                    SurfaceFormat::Rgba8(SurfaceAlpha::Opaque),
                    flui_layer::SurfaceMemory::Unbacked,
                )
                .with_buffer_key(SurfaceBufferKey::new(buf, 1)),
            )
        };

        // (a) Brand-new slot prepared when the painter's ledger is already past
        // MAX_IMPORT_CACHE_AGE draws: frame 1's import must not age out.
        kept.apply(&domain, surface_update(id, keyed(1)))
            .expect("surface fits");
        assert!(!kept.prepare(&domain));
        let draw_late = DrawTick::from_count(MAX_IMPORT_CACHE_AGE + 500);
        {
            let registry = kept.registry.as_mut().expect("prepared");
            registry.begin_draw(draw_late);
            assert_eq!(
                registry.oldest(MemoryClass::Cache, draw_late),
                None,
                "frame-1 import stamped at draw_late is not older than draw_late"
            );
            let aged = registry.evict_oldest(
                MemoryClass::Cache,
                draw_late.before(MAX_IMPORT_CACHE_AGE),
                u64::MAX,
            );
            assert_eq!(aged.bytes, 0, "frame-1 import must not age out on frame 1");
            assert_eq!(registry.import_cache.len(), 1);
        }

        // (b) Steady-state frame N+1: cache hit in prepare() before begin_draw(N+1)
        // must not be evicted in-frame during draw N+1's memory pass.
        kept.apply(&domain, surface_update(id, keyed(1)))
            .expect("surface fits");
        assert!(!kept.prepare(&domain));
        let draw_next = draw_late.next();
        {
            let registry = kept.registry.as_mut().expect("prepared");
            registry.begin_draw(draw_next);
            assert_eq!(
                registry.oldest(MemoryClass::Cache, draw_next),
                None,
                "current-frame cache hit must not be evictable in-frame"
            );
            let eviction_result = registry.evict_oldest(MemoryClass::Cache, draw_next, u64::MAX);
            assert_eq!(
                eviction_result.bytes, 0,
                "current-frame import must survive tight-budget eviction"
            );
            assert_eq!(registry.import_cache.len(), 1);
        }
    }

    /// Per-slot missing-texture tracking stays bounded at
    /// `MAX_OWED_TEXTURES_PER_SLOT` and `ready_damage` stays bounded at
    /// `MAX_READY_DAMAGE_PER_SLOT` even across 200 distinct unregistered ids.
    #[test]
    fn owed_bounds_and_ready_damage_stay_bounded_across_many_missing_textures() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "owed_bounds_and_ready_damage_stay_bounded_across_many_missing_textures",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let mut registry = ExternalTextureRegistry::new(&domain);
        let slot = None;
        for i in 0..200_u64 {
            let x = i as i32;
            registry.note_missing_texture(
                slot,
                TextureId::new(1000 + i),
                Rect::from_min_max(Point::new(x, 0), Point::new(x + 1, 4)),
            );
        }
        let tracked = registry.owed_bounds.get(&slot).expect("slot owed recorded");
        assert_eq!(
            tracked.by_id.len(),
            MAX_OWED_TEXTURES_PER_SLOT,
            "distinct tracked ids capped"
        );
        assert!(
            tracked.overflow.is_some(),
            "overflow rect holds coalesced bounds past cap"
        );

        let pixel = flui_painting::paint::Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
        for i in 0..200_u64 {
            registry
                .upload(&domain, TextureId::new(1000 + i), &pixel)
                .expect("texture registers");
        }
        let drained = registry.drain_owed_damage(slot);
        assert!(
            drained.len() <= MAX_READY_DAMAGE_PER_SLOT,
            "ready_damage capped at MAX_READY_DAMAGE_PER_SLOT, got {}",
            drained.len()
        );
        let union = drained
            .into_iter()
            .reduce(union_pixel_rects)
            .expect("damage promoted");
        assert_eq!(union.left(), 0);
        assert_eq!(union.right(), 200);
        assert_eq!(union.top(), 0);
        assert_eq!(union.bottom(), 4);
    }

    /// `KeptTextures` carries a slot's owed bounds across `set_owed_bounds`,
    /// promotes them when `prepare` uploads the newly arrived texture for that
    /// slot, and hands them out through `drain_owed_damage` (ADR-0463 §3).
    #[test]
    fn kept_textures_promotes_owed_bounds_for_slot_across_prepare() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "kept_textures_promotes_owed_bounds_for_slot_across_prepare",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let slot = SlotId::new_gen(0, flui_foundation::generation::Generation::FIRST);
        let id = TextureId::new(42);
        let expected = Rect::from_min_max(Point::new(10, 20), Point::new(50, 60));

        let mut owed = SlotOwedBounds::default();
        owed.insert(id, expected);

        let mut kept = KeptTextures::default();
        kept.set_owed_bounds(slot, owed);
        let img = flui_painting::paint::Image::from_rgba8(2, 2, [0, 255, 0, 255].repeat(4));
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, img)]),
        )
        .expect("texture update accepted");

        assert!(kept.prepare(&domain), "waiting image uploaded");
        let drained = kept.drain_owed_damage(slot);
        assert_eq!(drained, vec![expected]);
        assert!(
            kept.drain_owed_damage(slot).is_empty(),
            "drained damage is not repeated"
        );
    }
}
