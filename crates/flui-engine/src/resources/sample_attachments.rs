//! The four-sample colour attachments of the passes that draw tessellated
//! geometry (ADR-0454 §3), the one owner of multisample attachments.
//!
//! An attachment never outlives its pass: it loads `Clear`, stores `Discard`
//! and resolves into its target's image, so it is created with
//! `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT` and one texture of a size and
//! format serves every pass of that size in turn. A pass takes an entry when
//! it opens; passes of one frame run in the order they were encoded, so two
//! passes of one size share the entry.
//!
//! The cache is a holder of the memory ledger (ADR-0461) with no byte bound
//! of its own: an entry the open frame's passes took is pinned until the
//! frame ends, and an idle one is transient, aged by the draw that last took
//! it and evicted after [`IDLE_EVICTION_DRAWS`] draws, by the ledger's one
//! order when the budget needs room, and by the transient reclaims. The
//! ledger's hard limit is what refuses a new entry
//! ([`MemoryLedger::admit`]). An entry the cache drops may still be read by
//! submitted work, so its bytes are retired, not released.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;

use crate::pipelines::variants::Samples;
use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder, MemoryLedger,
};
pub(crate) use crate::resources::texture_pool::IDLE_EVICTION_DRAWS;

/// What an attachment is found by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AttachmentKey {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    samples: Samples,
}

impl AttachmentKey {
    /// The bytes of the attachment, `None` when they overflow or the format
    /// has no per-texel size.
    fn bytes(self) -> Option<u64> {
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

/// Why the cache gave a pass no attachment: the ledger's hard limit refused
/// its bytes with everything else the engine holds, or its bytes overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttachmentRefused {
    /// The bytes the attachment would hold, `u64::MAX` when they overflow.
    pub(crate) requested: u64,
    /// The ledger's hard limit when it refused.
    pub(crate) limit: u64,
}

/// The four-sample attachments of the passes that draw tessellated geometry.
pub(crate) struct SampleAttachments {
    device: Arc<wgpu::Device>,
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
        Self {
            device,
            entries: Vec::new(),
            held_bytes: 0,
            now: DrawTick::default(),
            holding: None,
            dropped: DroppedBytes::default(),
            creations: 0,
        }
    }

    /// The attachment of `width` by `height` in `format` at `samples` for a
    /// pass opening now, created when the cache holds none and `ledger` admits
    /// its bytes under its hard limit.
    pub(crate) fn take(
        &mut self,
        ledger: &mut MemoryLedger,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        samples: Samples,
    ) -> Result<wgpu::TextureView, AttachmentRefused> {
        let key = AttachmentKey {
            width: width.max(1),
            height: height.max(1),
            format,
            samples,
        };
        let now = self.now;
        self.holding = Some(now);
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
            entry.last_taken = now;
            return Ok(entry.view.clone());
        }
        let limit = ledger.hard_limit();
        let Some(bytes) = key.bytes() else {
            return Err(AttachmentRefused {
                requested: u64::MAX,
                limit,
            });
        };
        if ledger.admit("multisample attachment bytes", bytes).is_err() {
            return Err(AttachmentRefused {
                requested: bytes,
                limit,
            });
        }
        Ok(self.create_entry(key, bytes, now))
    }

    /// Atomically admits and returns `(colour, Depth16Unorm)` attachments of
    /// `width` by `height` at `samples` (ADR-0481 §3).
    ///
    /// Sums the bytes of whichever of the two keys are not already cached and
    /// checks that sum in one `MemoryLedger::admit` call before creating
    /// either texture, so a failed depth admission never creates and strands a
    /// colour texture.
    pub(crate) fn take_pair(
        &mut self,
        ledger: &mut MemoryLedger,
        width: u32,
        height: u32,
        color_format: wgpu::TextureFormat,
        samples: Samples,
    ) -> Result<(wgpu::TextureView, wgpu::TextureView), AttachmentRefused> {
        let w = width.max(1);
        let h = height.max(1);
        let color_key = AttachmentKey {
            width: w,
            height: h,
            format: color_format,
            samples,
        };
        let depth_key = AttachmentKey {
            width: w,
            height: h,
            format: wgpu::TextureFormat::Depth16Unorm,
            samples,
        };
        let now = self.now;
        let color_idx = self.entries.iter().position(|e| e.key == color_key);
        let depth_idx = self.entries.iter().position(|e| e.key == depth_key);

        let limit = ledger.hard_limit();
        let color_needed = if color_idx.is_none() {
            let Some(bytes) = color_key.bytes() else {
                return Err(AttachmentRefused {
                    requested: u64::MAX,
                    limit,
                });
            };
            bytes
        } else {
            0
        };
        let depth_needed = if depth_idx.is_none() {
            let Some(bytes) = depth_key.bytes() else {
                return Err(AttachmentRefused {
                    requested: u64::MAX,
                    limit,
                });
            };
            bytes
        } else {
            0
        };
        let Some(total_needed) = color_needed.checked_add(depth_needed) else {
            return Err(AttachmentRefused {
                requested: u64::MAX,
                limit,
            });
        };
        if total_needed > 0
            && ledger
                .admit("multisample attachment bytes", total_needed)
                .is_err()
        {
            return Err(AttachmentRefused {
                requested: total_needed,
                limit,
            });
        }

        self.holding = Some(now);
        let color_view = match color_idx {
            Some(idx) => {
                let entry = &mut self.entries[idx];
                entry.last_taken = now;
                entry.view.clone()
            }
            None => self.create_entry(color_key, color_needed, now),
        };
        let depth_view = match depth_idx {
            Some(idx) => {
                let entry = &mut self.entries[idx];
                entry.last_taken = now;
                entry.view.clone()
            }
            None => self.create_entry(depth_key, depth_needed, now),
        };
        Ok((color_view, depth_view))
    }

    fn create_entry(&mut self, key: AttachmentKey, bytes: u64, now: DrawTick) -> wgpu::TextureView {
        let label = if key.format == wgpu::TextureFormat::Depth16Unorm {
            "FLUI Stroke Depth Attachment"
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
            .filter(|e| {
                e.key.format != wgpu::TextureFormat::Depth16Unorm && e.key.samples == samples
            })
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
        if class != MemoryClass::Transient {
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
            .take(ledger, 64, 32, RGBA, Samples::Four)
            .expect("fits");
        cache
            .take(ledger, 64, 32, RGBA, Samples::Four)
            .expect("fits");
        assert_eq!((cache.len(), cache.take_creations()), (1, 1));
        cache
            .take(
                ledger,
                64,
                32,
                wgpu::TextureFormat::Bgra8Unorm,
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
            .take(ledger, 64, 32, RGBA, Samples::Four)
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
            .take(ledger, 128, 128, RGBA, Samples::Four)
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
                wgpu::TextureFormat::Rgba16Float,
                Samples::Four,
            )
            .expect_err("265,420,800 B is past the 167,772,160 B limit");
        assert_eq!((hdr.requested, hdr.limit), (265_420_800, 160 * MIB));
        assert_eq!(cache.take_creations(), 0);
        // Atomic pair refusal: 4K RGBA8 (132.7 MB) + 4K Depth16Unorm (66.4 MB) = 199.1 MB > 160 MiB.
        // Neither texture is created or stranded.
        let pair_refused = cache
            .take_pair(ledger, 3840, 2160, RGBA, Samples::Four)
            .expect_err("4K 4x colour + 4x depth exceeds 160 MiB limit");
        assert_eq!(pair_refused.requested, 132_710_400 + 66_355_200);
        assert_eq!(cache.len(), 0, "no stranded colour texture created");
        assert_eq!(cache.take_creations(), 0);
        cache
            .take(ledger, 3840, 2160, RGBA, Samples::Four)
            .expect("fits the limit");
        ledger.measure(&mut [&mut cache]);
        cache
            .take(ledger, 3840, 2160, RGBA, Samples::Four)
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
                .take(ledger, size.0, size.1, RGBA, Samples::Four)
                .expect("both fit");
            next_draw(ledger, &mut cache);
            evict_aged(ledger, &mut [&mut cache]);
        }
        assert_eq!(cache.take_creations(), 2);
    }
}
