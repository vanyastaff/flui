//! The attachments one pass alone touches (ADR-0454 §3, ADR-0481 §3,
//! ADR-0542 §2): the four-sample colour a pass resolves, and the depth a pass
//! clears, tests against and drops. They serve the passes that draw
//! tessellated geometry and those of the 3D scenes.
//!
//! An attachment never outlives its pass: it loads `Clear` and stores
//! `Discard`, and what the pass leaves is in the image it writes or resolves
//! into. So it is created with `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT`,
//! which a tile-based GPU backs with no memory, and one texture of a size,
//! format and sample count serves every pass that asks for it in turn. A pass
//! takes its entries when it is prepared; the passes of one frame run one after
//! another whichever encoder records them, so two of them share an entry.
//!
//! The cache is a holder of the memory ledger (ADR-0461) with no byte bound
//! of its own: an entry the open frame's passes took is pinned until the
//! frame ends, and an idle one is transient, aged by the draw that last took
//! it and evicted after [`IDLE_EVICTION_DRAWS`] draws, by the ledger's one
//! order when the budget needs room, and by the transient reclaims. The
//! ledger's hard limit is what refuses a new entry
//! ([`MemoryLedger::admit`]). An entry the cache drops may still be read by
//! submitted work, so its bytes are retired, not released.
//!
//! On an adapter that says a transient attachment saves memory
//! (`AdapterInfo::transient_saves_memory`), an entry is charged no bytes: none
//! is refused and evicting one frees nothing, so its age and the transient
//! reclaims alone end it.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;

use crate::device::samples::Samples;
use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder, MemoryLedger,
};
pub(crate) use crate::resources::texture_pool::IDLE_EVICTION_DRAWS;

/// What an attachment is found by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttachmentKey {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) samples: Samples,
}

impl AttachmentKey {
    /// The bytes of the attachment, `None` when they overflow or the format
    /// has no per-texel size.
    pub(crate) fn bytes(self) -> Option<u64> {
        let texel = u64::from(self.format.block_copy_size(None)?);
        u64::from(self.width)
            .checked_mul(u64::from(self.height))?
            .checked_mul(texel)?
            .checked_mul(u64::from(self.samples.count()))
    }
}

struct Entry {
    key: AttachmentKey,
    view: wgpu::TextureView,
    bytes: u64,
    /// The draw of the last pass that took the entry.
    last_taken: DrawTick,
}

/// Why the cache gave a pass no attachments: the ledger's hard limit refused
/// its bytes with everything else the engine holds, or its bytes overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttachmentRefused {
    /// The bytes the missing attachments would hold, `u64::MAX` when they overflow.
    pub(crate) requested: u64,
    /// The ledger's hard limit when it refused.
    pub(crate) limit: u64,
}

/// The attachments the passes of a painter take in turn.
pub(crate) struct SampleAttachments {
    device: Arc<wgpu::Device>,
    /// Whether the adapter backs an attachment with no memory, so that an entry
    /// is charged nothing.
    is_memoryless: bool,
    entries: Vec<Entry>,
    /// The bytes of `entries`.
    held_bytes: u64,
    /// The ledger's tick, as the last draw began.
    now: DrawTick,
    /// The draw whose passes took entries and has not ended: its entries are
    /// pinned until [`Self::end_frame`].
    holding: Option<DrawTick>,
    /// The entries dropped since the last report.
    dropped: DroppedBytes,
    /// Textures created since [`Self::take_creations`] last read them.
    creations: u64,
}

impl SampleAttachments {
    pub(crate) fn new(device: Arc<wgpu::Device>) -> Self {
        let adapter = device.adapter_info();
        Self::on(device, &adapter)
    }

    /// [`Self::new`] on a device of `adapter`.
    fn on(device: Arc<wgpu::Device>, adapter: &wgpu::AdapterInfo) -> Self {
        Self {
            device,
            is_memoryless: adapter.transient_saves_memory == Some(true),
            entries: Vec::new(),
            held_bytes: 0,
            now: DrawTick::default(),
            holding: None,
            dropped: DroppedBytes::default(),
            creations: 0,
        }
    }

    /// The attachments of `width` by `height` at `samples` for the passes
    /// opening now, one for each of `formats`: what the cache holds, and what
    /// it creates once `ledger` admits all the missing bytes together under
    /// its hard limit, so a refusal creates none of them.
    ///
    /// A format named twice is one texture, for two passes that run in turn;
    /// the attachments of one pass differ in format.
    pub(crate) fn take<const N: usize>(
        &mut self,
        ledger: &mut MemoryLedger,
        width: u32,
        height: u32,
        formats: [wgpu::TextureFormat; N],
        samples: Samples,
    ) -> Result<[wgpu::TextureView; N], AttachmentRefused> {
        let keys = formats.map(|format| AttachmentKey {
            width: width.max(1),
            height: height.max(1),
            format,
            samples,
        });
        let limit = ledger.hard_limit();
        let refused = |requested| AttachmentRefused { requested, limit };
        let mut missing = 0_u64;
        for (index, key) in keys.iter().enumerate() {
            if keys[..index].contains(key) || self.entries.iter().any(|entry| entry.key == *key) {
                continue;
            }
            missing = self
                .charge(*key)
                .and_then(|bytes| missing.checked_add(bytes))
                .ok_or_else(|| refused(u64::MAX))?;
        }
        if missing > 0
            && ledger
                .admit("multisample attachment bytes", missing)
                .is_err()
        {
            return Err(refused(missing));
        }
        let now = self.now;
        self.holding = Some(now);
        Ok(keys.map(|key| {
            if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
                entry.last_taken = now;
                return entry.view.clone();
            }
            self.create_entry(key, now)
        }))
    }

    /// The bytes the ledger counts for the attachment of `key`: those of its
    /// texels, and none on an adapter that backs it with no memory. `None` as
    /// [`AttachmentKey::bytes`] answers it.
    fn charge(&self, key: AttachmentKey) -> Option<u64> {
        let bytes = key.bytes()?;
        Some(if self.is_memoryless { 0 } else { bytes })
    }

    fn create_entry(&mut self, key: AttachmentKey, now: DrawTick) -> wgpu::TextureView {
        let bytes = self
            .charge(key)
            .expect("BUG: the ledger admitted the bytes of every attachment created");
        let label = if key.format.is_depth_stencil_format() {
            "FLUI Pass Depth Attachment"
        } else {
            "FLUI Multisample Attachment"
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: key.width,
                height: key.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: key.samples.count(),
            dimension: wgpu::TextureDimension::D2,
            format: key.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.creations = self.creations.saturating_add(1);
        self.held_bytes = self.held_bytes.saturating_add(bytes);
        self.entries.push(Entry {
            key,
            view: view.clone(),
            bytes,
            last_taken: now,
        });
        view
    }

    /// The frame ended: no pass holds an entry, and every entry is idle.
    pub(crate) fn end_frame(&mut self) {
        self.holding = None;
    }

    /// The textures created since the last call, which a frame reports as
    /// `GpuWork::texture_creations`.
    pub(crate) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.creations)
    }

    /// Whether `entry` is held by the open frame's passes.
    fn is_held(&self, entry: &Entry) -> bool {
        self.holding == Some(entry.last_taken)
    }

    /// The bytes the entries hold.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn held_bytes(&self) -> u64 {
        self.held_bytes
    }

    /// The entries held.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Number of `Depth16Unorm` entries currently held.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn depth_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.key.format == wgpu::TextureFormat::Depth16Unorm)
            .count()
    }

    /// Number of colour (non-depth) entries currently held at `samples`.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn color_entries(&self, samples: Samples) -> usize {
        self.entries
            .iter()
            .filter(|e| !e.key.format.is_depth_stencil_format() && e.key.samples == samples)
            .count()
    }
}

impl MemoryHolder for SampleAttachments {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let kind = MemoryHolderKind::MultisampleAttachments;
        let pinned = self
            .entries
            .iter()
            .filter(|entry| self.is_held(entry))
            .map(|entry| entry.bytes)
            .sum::<u64>();
        report.held(kind, MemoryClass::Pinned, pinned);
        report.held(
            kind,
            MemoryClass::Transient,
            self.held_bytes.saturating_sub(pinned),
        );
        report.dropped(kind, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        // The order asks for an entry to free bytes with.
        if class != MemoryClass::Transient || self.is_memoryless {
            return None;
        }
        self.entries
            .iter()
            .filter(|entry| !self.is_held(entry))
            .map(|entry| entry.last_taken)
            .filter(|taken| *taken < now)
            .min()
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        if class != MemoryClass::Transient {
            return Evicted::default();
        }
        let mut evicted = 0_u64;
        while evicted < need {
            let holding = self.holding;
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| holding != Some(entry.last_taken))
                .filter(|(_, entry)| entry.last_taken < before)
                .min_by_key(|(_, entry)| entry.last_taken)
                .map(|(index, _)| index)
            else {
                break;
            };
            let dropped = self.entries.swap_remove(oldest);
            self.held_bytes = self.held_bytes.saturating_sub(dropped.bytes);
            self.dropped.add(MemoryClass::Transient, dropped.bytes);
            evicted = evicted.saturating_add(dropped.bytes);
        }
        Evicted { bytes: evicted }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Transient).then_some(IDLE_EVICTION_DRAWS)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    use crate::resources::memory::{evict_aged, evict_class, evict_to};

    const RGBA: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    const MIB: u64 = 1024 * 1024;

    /// Begins the next draw of `cache` on `ledger`'s clock.
    fn next_draw(ledger: &mut MemoryLedger, cache: &mut SampleAttachments) {
        cache.end_frame();
        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
    }

    #[test]
    fn sample_attachments_are_shared_aged_and_bounded() {
        // Four times the colour bytes: 1920x1080 `Rgba8Unorm` is 8,294,400 B.
        let key = |width, height, format, samples| AttachmentKey {
            width,
            height,
            format,
            samples,
        };
        assert_eq!(
            key(1920, 1080, RGBA, Samples::Four).bytes(),
            Some(33_177_600)
        );
        assert_eq!(
            key(3840, 2160, RGBA, Samples::Four).bytes(),
            Some(132_710_400)
        );
        assert_eq!(
            key(3840, 2160, wgpu::TextureFormat::Rgba16Float, Samples::Four).bytes(),
            Some(265_420_800)
        );
        assert_eq!(
            key(1920, 1080, wgpu::TextureFormat::Depth16Unorm, Samples::Four).bytes(),
            Some(16_588_800)
        );
        assert_eq!(
            key(3840, 2160, wgpu::TextureFormat::Depth16Unorm, Samples::One).bytes(),
            Some(16_588_800)
        );

        let ledger = &mut MemoryLedger::default();
        let mut cache = SampleAttachments::new(crate::tests::support::noop_device());
        cache.begin_draw(ledger.tick());

        // Two passes of one size take one texture; another format takes another.
        cache
            .take(ledger, 64, 32, [RGBA], Samples::Four)
            .expect("fits");
        cache
            .take(ledger, 64, 32, [RGBA], Samples::Four)
            .expect("fits");
        assert_eq!((cache.len(), cache.take_creations()), (1, 1));
        cache
            .take(
                ledger,
                64,
                32,
                [wgpu::TextureFormat::Bgra8Unorm],
                Samples::Four,
            )
            .expect("fits");
        assert_eq!((cache.len(), cache.take_creations()), (2, 1));
        let both = 2 * 64 * 32 * 4 * 4;
        assert_eq!(cache.held_bytes(), both);

        // Taken by the open frame they are pinned; once it ends, transient.
        let memory = ledger.measure(&mut [&mut cache]);
        assert_eq!((memory.pinned, memory.transient), (both, 0));
        assert_eq!(
            memory.holder(MemoryHolderKind::MultisampleAttachments),
            both
        );
        cache.end_frame();
        let memory = ledger.measure(&mut [&mut cache]);
        assert_eq!((memory.pinned, memory.transient), (0, both));

        // An entry no pass took for more than `IDLE_EVICTION_DRAWS` draws
        // goes in the memory pass.
        for _ in 0..IDLE_EVICTION_DRAWS {
            next_draw(ledger, &mut cache);
            evict_aged(ledger, &mut [&mut cache]);
        }
        assert_eq!(cache.len(), 2, "kept through its last idle draw");
        cache
            .take(ledger, 64, 32, [RGBA], Samples::Four)
            .expect("held");
        next_draw(ledger, &mut cache);
        evict_aged(ledger, &mut [&mut cache]);
        assert_eq!(cache.len(), 1, "the untaken format aged out");
        assert_eq!(cache.held_bytes(), 64 * 32 * 4 * 4);
        assert_eq!(
            cache.dropped.total(),
            64 * 32 * 4 * 4,
            "an aged entry's bytes retire until its submission completes"
        );

        // The ledger's one order evicts an idle entry for room, and never one
        // the open frame took.
        let held = cache
            .take(ledger, 128, 128, [RGBA], Samples::Four)
            .expect("fits");
        drop(held);
        evict_to(ledger, &mut [&mut cache], 0);
        assert_eq!(cache.len(), 1, "the idle entry went, the taken one stays");
        assert_eq!(cache.held_bytes(), 128 * 128 * 4 * 4);

        // The transient reclaims leave none, the entry taken last included.
        cache.end_frame();
        evict_class(ledger, &mut [&mut cache], MemoryClass::Transient);
        assert_eq!((cache.len(), cache.held_bytes()), (0, 0));
        assert_eq!(cache.take_creations(), 1, "the 128 px entry");

        // The hard limit refuses a creation, and an attachment the cache
        // holds is never refused. A budget of 40 MiB is a 160 MiB limit: a
        // 4K `Rgba16Float` attachment passes it, a 4K `Rgba8Unorm` fits.
        ledger.set_explicit_budget(Some(40 * MIB));
        let hdr = cache
            .take(
                ledger,
                3840,
                2160,
                [wgpu::TextureFormat::Rgba16Float],
                Samples::Four,
            )
            .expect_err("265,420,800 B is past the 167,772,160 B limit");
        assert_eq!((hdr.requested, hdr.limit), (265_420_800, 160 * MIB));
        assert_eq!(cache.take_creations(), 0);
        // Atomic pair refusal: 4K RGBA8 (132.7 MB) + 4K Depth16Unorm (66.4 MB) = 199.1 MB > 160 MiB.
        // Neither texture is created or stranded.
        let pair_refused = cache
            .take(
                ledger,
                3840,
                2160,
                [RGBA, wgpu::TextureFormat::Depth16Unorm],
                Samples::Four,
            )
            .expect_err("4K 4x colour + 4x depth exceeds 160 MiB limit");
        assert_eq!(pair_refused.requested, 132_710_400 + 66_355_200);
        assert_eq!(cache.len(), 0, "no stranded colour texture created");
        assert_eq!(cache.take_creations(), 0);
        cache
            .take(ledger, 3840, 2160, [RGBA], Samples::Four)
            .expect("fits the limit");
        ledger.measure(&mut [&mut cache]);
        cache
            .take(ledger, 3840, 2160, [RGBA], Samples::Four)
            .expect("held, not admitted again");

        // Two windows of different sizes that alternate create nothing after
        // their first draws.
        ledger.set_explicit_budget(None);
        evict_class(ledger, &mut [&mut cache], MemoryClass::Transient);
        cache.take_creations();
        for draw in 0..3 * IDLE_EVICTION_DRAWS {
            let size = if draw % 2 == 0 {
                (800, 600)
            } else {
                (1920, 1080)
            };
            cache
                .take(ledger, size.0, size.1, [RGBA], Samples::Four)
                .expect("both fit");
            next_draw(ledger, &mut cache);
            evict_aged(ledger, &mut [&mut cache]);
        }
        assert_eq!(cache.take_creations(), 2);
    }

    /// An adapter that backs an attachment with no memory is charged none for it:
    /// the hard limit refuses no size there, the ledger's order leaves the
    /// attachments alone, and they go by their age and by the reclaims. An
    /// adapter that saves nothing, or does not say, is charged every byte.
    #[test]
    fn an_attachment_without_memory_is_charged_none() {
        let texels = 4 * 64 * 32 * 4;
        for (saves, charged) in [(Some(true), 0), (Some(false), texels), (None, texels)] {
            let mut adapter =
                wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, wgpu::Backend::Metal);
            adapter.transient_saves_memory = saves;
            let ledger = &mut MemoryLedger::default();
            // A limit four bytes short of the attachment.
            ledger.set_explicit_budget(Some(texels / 4 - 1));
            let mut cache = SampleAttachments::on(crate::tests::support::noop_device(), &adapter);
            cache.begin_draw(ledger.tick());
            let taken = cache.take(ledger, 64, 32, [RGBA], Samples::Four);
            assert_eq!(taken.is_ok(), charged == 0, "{saves:?}");

            ledger.set_explicit_budget(None);
            cache
                .take(ledger, 64, 32, [RGBA], Samples::Four)
                .expect("fits");
            assert_eq!(ledger.measure(&mut [&mut cache]).pinned, charged);
            assert_eq!(cache.held_bytes(), charged, "{saves:?}");

            // Over its budget the ledger evicts an idle attachment where that
            // frees something.
            next_draw(ledger, &mut cache);
            let _pinned = ledger.charge(MemoryHolderKind::Glyphs, MemoryClass::Pinned, 1);
            evict_to(ledger, &mut [&mut cache], 0);
            assert_eq!(cache.len(), usize::from(charged == 0), "{saves:?}");

            cache
                .take(ledger, 64, 32, [RGBA], Samples::Four)
                .expect("fits");
            for _ in 0..=IDLE_EVICTION_DRAWS {
                next_draw(ledger, &mut cache);
                evict_aged(ledger, &mut [&mut cache]);
            }
            assert_eq!(cache.len(), 0, "{saves:?}: it goes by its age");
            cache
                .take(ledger, 64, 32, [RGBA], Samples::Four)
                .expect("fits");
            cache.end_frame();
            evict_class(ledger, &mut [&mut cache], MemoryClass::Transient);
            assert_eq!(cache.len(), 0, "{saves:?}: a reclaim takes it");

            // A size whose bytes overflow is refused whoever backs it.
            let overflow = cache
                .take(ledger, u32::MAX, u32::MAX, [RGBA], Samples::Four)
                .expect_err("no texture has this size");
            assert_eq!(overflow.requested, u64::MAX, "{saves:?}");
        }
    }

    /// The colour of a scene's opaque pass and the accumulation target of its
    /// translucent one are one texture where their formats are the same: the
    /// passes run in turn, and each clears it.
    #[test]
    fn a_format_named_twice_is_one_attachment() {
        let half = wgpu::TextureFormat::Rgba16Float;
        let weight = wgpu::TextureFormat::R16Float;
        let ledger = &mut MemoryLedger::default();
        let mut cache = SampleAttachments::new(crate::tests::support::noop_device());
        cache.begin_draw(ledger.tick());
        let [color, accum, weights] = cache
            .take(ledger, 64, 32, [half, half, weight], Samples::Four)
            .expect("fits");
        assert_eq!(color, accum);
        assert_ne!(accum, weights);
        let bytes = 64 * 32 * 4 * (8 + 2);
        assert_eq!((cache.len(), cache.held_bytes()), (2, bytes));

        // The ledger is asked for the bytes of the two textures, once each: a
        // limit they fill admits them, and one more row is past it.
        let ledger = &mut MemoryLedger::default();
        ledger.set_explicit_budget(Some(bytes / 4));
        assert_eq!(ledger.hard_limit(), bytes);
        let mut cache = SampleAttachments::new(crate::tests::support::noop_device());
        let refused = cache
            .take(ledger, 64, 33, [half, half, weight], Samples::Four)
            .expect_err("a row past the limit");
        assert_eq!(refused.requested, bytes / 32 * 33);
        assert_eq!(cache.len(), 0, "a refusal creates none of them");
        cache
            .take(ledger, 64, 32, [half, half, weight], Samples::Four)
            .expect("the limit to the byte");
    }
}
