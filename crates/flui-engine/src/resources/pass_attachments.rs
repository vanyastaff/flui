//! The attachments one pass alone touches (ADR-0454 §3, ADR-0481 §3,
//! ADR-0542 §2): the four-sample colour a pass resolves, and the depth a pass
//! clears, tests against and drops. They serve the passes that draw
//! tessellated geometry, the early-Z passes and those of the 3D scenes.
//!
//! An attachment never outlives its pass: it loads `Clear` and stores
//! `Discard`, and what the pass leaves is in the image it writes or resolves
//! into. So its texture is transient ([`attachment_usage`]), which a tile-based
//! GPU backs with no memory, and one texture of a size, format and sample count
//! serves every pass that asks for it in turn. A pass takes its entries when it
//! is prepared; the passes of one frame run one after another whichever encoder
//! records them, so two of them share an entry.
//!
//! The cache is a holder of the memory ledger (ADR-0461) with no byte bound
//! of its own: an entry the open frame's passes took is pinned until the
//! frame ends, and an idle one is transient, aged by the draw that last took
//! it and evicted after [`IDLE_EVICTION_DRAWS`] draws, by the ledger's one
//! order when the budget needs room, and by the transient reclaims. The
//! ledger's hard limit is what refuses a new entry ([`MemoryLedger::admit`]);
//! one whose pass has another route is refused by it too, and is not weighed
//! against the rest of the frame that makes it ([`MemoryLedger::admit_spare`]).
//! An entry the cache drops may still be read by submitted work, so its bytes
//! are retired, not released.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;

use crate::device::samples::Samples;
use crate::resources::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder, MemoryLedger,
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

/// The single-sample pool textures a four-sample pass of one size needs beside
/// its attachments: the copy it is seeded from, and, over a rect, the one it
/// resolves into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SampleScratches {
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) count: usize,
}

/// Why the cache gave a pass no attachments: the ledger's hard limit refused
/// its bytes with everything else the engine holds, or its bytes overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttachmentRefused {
    /// The bytes the missing attachments and the scratches of their pass would
    /// hold, `u64::MAX` when they overflow.
    pub(crate) requested: u64,
    /// The ledger's hard limit when it refused.
    pub(crate) limit: u64,
}

impl AttachmentRefused {
    fn of(requested: u64, ledger: &MemoryLedger) -> Self {
        Self {
            requested,
            limit: ledger.hard_limit(),
        }
    }
}

fn keys<const N: usize>(
    width: u32,
    height: u32,
    formats: [wgpu::TextureFormat; N],
    samples: Samples,
) -> [AttachmentKey; N] {
    formats.map(|format| AttachmentKey {
        width: width.max(1),
        height: height.max(1),
        format,
        samples,
    })
}

/// The usage of a texture no pass loads or stores: an attachment, transient
/// where `device` knows the word. Every native backend does.
fn attachment_usage(device: &wgpu::Device) -> wgpu::TextureUsages {
    let knows_transient = match device.adapter_info().backend {
        #[cfg(target_arch = "wasm32")]
        wgpu::Backend::BrowserWebGpu => names_transient_attachments(&js_sys::global()),
        _ => true,
    };
    let transient = if knows_transient {
        wgpu::TextureUsages::TRANSIENT_ATTACHMENT
    } else {
        wgpu::TextureUsages::empty()
    };
    wgpu::TextureUsages::RENDER_ATTACHMENT | transient
}

/// Whether the WebGPU of the page whose global object is `global` has the usage
/// of a transient attachment. Chrome has it since 146, Firefox since 157 and
/// Safari not yet, and a browser refuses a texture whose usage has a bit it
/// does not know, which wgpu passes on as it is.
#[cfg(target_arch = "wasm32")]
fn names_transient_attachments(global: &js_sys::Object) -> bool {
    js_sys::Reflect::get(global, &js_sys::JsString::from("GPUTextureUsage"))
        .and_then(|usages| {
            js_sys::Reflect::has(&usages, &js_sys::JsString::from("TRANSIENT_ATTACHMENT"))
        })
        .unwrap_or(false)
}

/// The attachments the passes of a painter take in turn.
pub(crate) struct PassAttachments {
    device: Arc<wgpu::Device>,
    /// The usage of every entry's texture.
    usage: wgpu::TextureUsages,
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

impl PassAttachments {
    pub(crate) fn new(device: Arc<wgpu::Device>) -> Self {
        Self {
            usage: attachment_usage(&device),
            device,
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
        let keys = keys(width, height, formats, samples);
        let missing = self.missing_bytes(ledger, &keys)?;
        if missing > 0 && ledger.admit("pass attachment bytes", missing).is_err() {
            return Err(AttachmentRefused::of(missing, ledger));
        }
        Ok(self.grant(keys))
    }

    /// Whether [`Self::take`] of these attachments would be granted with
    /// `beside` bytes more, which the same pass needs.
    pub(crate) fn room_for<const N: usize>(
        &self,
        ledger: &MemoryLedger,
        (width, height): (u32, u32),
        formats: [wgpu::TextureFormat; N],
        samples: Samples,
        beside: u64,
    ) -> Result<(), AttachmentRefused> {
        let missing = self
            .missing_bytes(ledger, &keys(width, height, formats, samples))?
            .saturating_add(beside);
        if missing > 0 && !ledger.has_room(missing) {
            return Err(AttachmentRefused::of(missing, ledger));
        }
        Ok(())
    }

    /// [`Self::take`] of one attachment for a pass whose draws have another
    /// route ([`MemoryLedger::admit_spare`]): refused where it does not fit
    /// beside the rest, and not weighed against what the frame that makes it asks
    /// for after it. From the next reading of the ledger on it is memory the
    /// engine holds, as any other attachment.
    pub(crate) fn take_spare(
        &mut self,
        ledger: &mut MemoryLedger,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        samples: Samples,
    ) -> Result<wgpu::TextureView, AttachmentRefused> {
        let keys = keys(width, height, [format], samples);
        let missing = self.missing_bytes(ledger, &keys)?;
        if missing > 0 && !ledger.admit_spare(missing) {
            return Err(AttachmentRefused::of(missing, ledger));
        }
        let [view] = self.grant(keys);
        Ok(view)
    }

    /// The bytes of the attachments of `keys` the cache does not hold, refused
    /// where they overflow.
    fn missing_bytes(
        &self,
        ledger: &MemoryLedger,
        keys: &[AttachmentKey],
    ) -> Result<u64, AttachmentRefused> {
        let mut missing = 0_u64;
        for (index, key) in keys.iter().enumerate() {
            if keys[..index].contains(key) || self.entries.iter().any(|entry| entry.key == *key) {
                continue;
            }
            missing = key
                .bytes()
                .and_then(|bytes| missing.checked_add(bytes))
                .ok_or_else(|| AttachmentRefused::of(u64::MAX, ledger))?;
        }
        Ok(missing)
    }

    /// The attachments of `keys`, held by the open frame: those the cache has,
    /// and the rest made now.
    fn grant<const N: usize>(&mut self, keys: [AttachmentKey; N]) -> [wgpu::TextureView; N] {
        let now = self.now;
        self.holding = Some(now);
        keys.map(|key| {
            if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
                entry.last_taken = now;
                return entry.view.clone();
            }
            self.create_entry(key, now)
        })
    }

    fn create_entry(&mut self, key: AttachmentKey, now: DrawTick) -> wgpu::TextureView {
        let bytes = key
            .bytes()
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
            usage: self.usage,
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

    /// The entries held in `format`, at any sample count.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn entries_of(&self, format: wgpu::TextureFormat) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.key.format == format)
            .count()
    }
}

impl MemoryHolder for PassAttachments {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let kind = MemoryHolderKind::PassAttachments;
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

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Transient {
            return EvictionResult::default();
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
        EvictionResult { bytes: evicted }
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
    fn next_draw(ledger: &mut MemoryLedger, cache: &mut PassAttachments) {
        cache.end_frame();
        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
    }

    #[test]
    fn pass_attachments_are_shared_aged_and_bounded() {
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
        let mut cache = PassAttachments::new(crate::tests::support::noop_device());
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
        assert_eq!(memory.holder(MemoryHolderKind::PassAttachments), both);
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

    /// An attachment taken to spare is refused where it does not fit beside the
    /// rest and those taken so before it, is not weighed against what the frame
    /// needs, and counts with the rest from the next reading on.
    #[test]
    fn an_attachment_to_spare_takes_no_room_of_the_frame() {
        let bytes = 64 * 32 * 4;
        let ledger = &mut MemoryLedger::default();
        ledger.set_explicit_budget(Some(bytes / 4));
        assert_eq!(ledger.hard_limit(), bytes);
        let mut cache = PassAttachments::new(crate::tests::support::noop_device());
        cache.begin_draw(ledger.tick());
        let past = u32::try_from(bytes + 1).expect("8,193 texels");
        let refused = cache
            .take_spare(ledger, past, 1, wgpu::TextureFormat::R8Unorm, Samples::One)
            .expect_err("a byte past the limit");
        assert_eq!((refused.requested, refused.limit), (bytes + 1, bytes));
        let needed = cache.take(
            ledger,
            past,
            1,
            [wgpu::TextureFormat::R8Unorm],
            Samples::One,
        );
        assert_eq!(needed.err(), Some(refused));
        assert_eq!(cache.len(), 0);

        let spare = cache
            .take_spare(ledger, 64, 32, RGBA, Samples::One)
            .expect("the limit to the byte");
        assert_eq!(cache.held_bytes(), bytes);
        cache
            .take_spare(ledger, 64, 1, RGBA, Samples::One)
            .expect_err("the first took the room to spare");
        ledger
            .admit("what the frame needs", bytes)
            .expect("the whole limit is left");
        let again = cache
            .take_spare(ledger, 64, 32, RGBA, Samples::One)
            .expect("held, so it needs no room");
        assert_eq!((spare == again, cache.take_creations()), (true, 1));

        let memory = ledger.measure(&mut [&mut cache]);
        assert_eq!((memory.pinned, memory.transient), (bytes, 0));
        assert!(!ledger.has_room(1), "the next request weighs it");

        // The first is counted once: twice the limit has room for one more.
        ledger.set_explicit_budget(Some(bytes / 2));
        assert!(cache.take_spare(ledger, 32, 64, RGBA, Samples::One).is_ok());
        assert_eq!(cache.take_creations(), 1);

        // What the cache holds is lent again, past the limit too.
        ledger.set_explicit_budget(Some(bytes / 8));
        assert!(!ledger.has_room(0));
        assert!(cache.take_spare(ledger, 64, 32, RGBA, Samples::One).is_ok());
        assert!(cache.take(ledger, 64, 32, [RGBA], Samples::One).is_ok());
        assert_eq!(cache.take_creations(), 0);
    }

    /// A colour a pass resolves and a depth it tests against ask for no memory
    /// where the GPU can do without.
    #[test]
    fn every_attachment_is_transient() {
        let ledger = &mut MemoryLedger::default();
        let mut cache = PassAttachments::new(crate::tests::support::noop_device());
        let formats = [RGBA, wgpu::TextureFormat::Depth16Unorm];
        let [color, stroke_depth] = cache
            .take(ledger, 64, 32, formats, Samples::Four)
            .expect("fits");
        let early_z = crate::device::samples::OCCLUDER_DEPTH;
        let early_z_depth = cache
            .take_spare(ledger, 64, 32, early_z, Samples::One)
            .expect("fits");
        for view in [color, stroke_depth, early_z_depth] {
            assert_eq!(
                view.texture().usage(),
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
                "{:?}",
                view.texture().format()
            );
        }
    }

    /// A size no attachment has is not a panic: the bytes that overflow are refused, and a region
    /// of no texels gets one.
    #[test]
    fn an_attachment_past_every_size_is_refused_and_an_empty_one_has_a_texel() {
        let ledger = &mut MemoryLedger::default();
        let mut cache = PassAttachments::new(crate::tests::support::noop_device());
        let refused = AttachmentRefused {
            requested: u64::MAX,
            limit: ledger.hard_limit(),
        };
        let every = u32::MAX;
        let taken = cache.take(ledger, every, every, [RGBA], Samples::Four);
        assert_eq!(taken.err(), Some(refused));
        let spared = cache.take_spare(ledger, every, every, RGBA, Samples::Four);
        assert_eq!(spared.err(), Some(refused));
        assert_eq!(cache.len(), 0);

        let [view] = cache
            .take(ledger, 0, 0, [RGBA], Samples::Four)
            .expect("fits");
        let texture = view.texture();
        assert_eq!((texture.width(), texture.height()), (1, 1));
    }

    /// The colour of a scene's opaque pass and the accumulation target of its
    /// translucent one are one texture where their formats are the same: the
    /// passes run in turn, and each clears it.
    #[test]
    fn a_format_named_twice_is_one_attachment() {
        let half = wgpu::TextureFormat::Rgba16Float;
        let weight = wgpu::TextureFormat::R16Float;
        let ledger = &mut MemoryLedger::default();
        let mut cache = PassAttachments::new(crate::tests::support::noop_device());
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
        let mut cache = PassAttachments::new(crate::tests::support::noop_device());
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

#[cfg(all(test, target_arch = "wasm32"))]
mod browser_tests {
    use js_sys::{JsString, Object, Reflect};

    use super::names_transient_attachments;

    /// The global object of a page whose `GPUTextureUsage` has `usages`.
    fn page(usages: &[(&str, u32)]) -> Object {
        let constants = Object::new();
        for &(name, bit) in usages {
            Reflect::set(
                &constants,
                &JsString::from(name),
                &js_sys::Number::from(bit),
            )
            .expect("a plain object takes a property");
        }
        let global = Object::new();
        Reflect::set(&global, &JsString::from("GPUTextureUsage"), &constants)
            .expect("a plain object takes a property");
        global
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn a_page_has_transient_attachments_where_its_webgpu_names_them() {
        let attachment = ("RENDER_ATTACHMENT", 0x10);
        let pages = [
            (page(&[attachment, ("TRANSIENT_ATTACHMENT", 0x20)]), true),
            (page(&[attachment]), false),
            (Object::new(), false),
        ];
        for (index, (global, names)) in pages.iter().enumerate() {
            assert_eq!(names_transient_attachments(global), *names, "page {index}");
        }
    }
}
