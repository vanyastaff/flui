//! The four-sample colour attachments of the passes that draw tessellated
//! geometry (ADR-0454 §3), the one owner of multisample attachments.
//!
//! An attachment never outlives its pass: it loads `Clear`, stores `Discard`
//! and resolves into its target's image, so it is created with
//! `RENDER_ATTACHMENT | TRANSIENT_ATTACHMENT` and one texture of a size and
//! format serves every pass of that size in turn. A pass takes an entry when
//! it opens; passes of one frame run in the order they were encoded, so two
//! passes of one size share the entry. The cache holds at most
//! [`MULTISAMPLE_ATTACHMENT_BYTES`], outside the prepared-resource budget,
//! drops an entry no pass took for [`IDLE_EVICTION_FRAMES`] of the painter's
//! frames, and is emptied by every reclaim.

use std::sync::Arc;

/// The bytes the cache may hold: 192 MiB, counted as width times height
/// times bytes per pixel times four samples.
pub(crate) const MULTISAMPLE_ATTACHMENT_BYTES: u64 = 192 * 1024 * 1024;

/// The painter frames an entry may go untaken before [`SampleAttachments::end_frame`]
/// drops it. One painter counts the frames of every window it serves.
pub(crate) const IDLE_EVICTION_FRAMES: u64 = 120;

/// The samples of every attachment the cache holds.
const SAMPLE_COUNT: u32 = 4;

/// What an attachment is found by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AttachmentKey {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
}

impl AttachmentKey {
    /// The bytes of the attachment, `None` when they overflow or the format
    /// has no per-texel size.
    fn bytes(self) -> Option<u64> {
        let texel = u64::from(self.format.block_copy_size(None)?);
        u64::from(self.width)
            .checked_mul(u64::from(self.height))?
            .checked_mul(texel)?
            .checked_mul(u64::from(SAMPLE_COUNT))
    }
}

struct Entry {
    key: AttachmentKey,
    view: wgpu::TextureView,
    bytes: u64,
    /// The painter frame of the last pass that took the entry.
    last_taken: u64,
}

/// Why the cache gave a pass no attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AttachmentRefused {
    /// The bytes the attachment would hold.
    pub(crate) requested: u64,
    /// The bytes the cache held when it refused: the entries taken this frame,
    /// which no drop frees, and for an attachment past the cap on its own the
    /// idle entries too.
    pub(crate) held: u64,
}

/// The four-sample attachments of the passes that draw tessellated geometry.
pub(crate) struct SampleAttachments {
    device: Arc<wgpu::Device>,
    entries: Vec<Entry>,
    held_bytes: u64,
    /// The painter frame, advanced by [`Self::end_frame`].
    frame: u64,
    /// Textures created since [`Self::take_creations`] last read them.
    creations: u64,
}

impl SampleAttachments {
    pub(crate) fn new(device: Arc<wgpu::Device>) -> Self {
        Self {
            device,
            entries: Vec::new(),
            held_bytes: 0,
            frame: 0,
            creations: 0,
        }
    }

    /// The attachment of `width` by `height` in `format` for a pass opening
    /// now, created when the cache holds none. A creation that does not fit
    /// [`MULTISAMPLE_ATTACHMENT_BYTES`] drops idle entries, least recently
    /// taken first, and is refused when it still does not fit.
    pub(crate) fn take(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<wgpu::TextureView, AttachmentRefused> {
        let key = AttachmentKey {
            width: width.max(1),
            height: height.max(1),
            format,
        };
        let frame = self.frame;
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
            entry.last_taken = frame;
            return Ok(entry.view.clone());
        }
        let refused = |held| AttachmentRefused {
            requested: key.bytes().unwrap_or(u64::MAX),
            held,
        };
        let Some(bytes) = key
            .bytes()
            .filter(|&bytes| bytes <= MULTISAMPLE_ATTACHMENT_BYTES)
        else {
            return Err(refused(self.held_bytes));
        };
        while self.held_bytes.saturating_add(bytes) > MULTISAMPLE_ATTACHMENT_BYTES {
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.last_taken < frame)
                .min_by_key(|(_, entry)| entry.last_taken)
                .map(|(index, _)| index)
            else {
                return Err(refused(self.held_bytes));
            };
            let dropped = self.entries.swap_remove(oldest);
            self.held_bytes = self.held_bytes.saturating_sub(dropped.bytes);
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FLUI Multisample Attachment"),
            size: wgpu::Extent3d {
                width: key.width,
                height: key.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: SAMPLE_COUNT,
            dimension: wgpu::TextureDimension::D2,
            format,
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
            last_taken: frame,
        });
        Ok(view)
    }

    /// Ends a painter frame: drops each entry no pass took for
    /// [`IDLE_EVICTION_FRAMES`] frames.
    pub(crate) fn end_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
        let frame = self.frame;
        let mut dropped = 0_u64;
        self.entries.retain(|entry| {
            let keep = frame.saturating_sub(entry.last_taken) < IDLE_EVICTION_FRAMES;
            if !keep {
                dropped = dropped.saturating_add(entry.bytes);
            }
            keep
        });
        self.held_bytes = self.held_bytes.saturating_sub(dropped);
    }

    /// Drops every entry: a reclaim at any pressure level and the transient
    /// reclaim of a context with no window shown.
    pub(crate) fn clear(&mut self) {
        self.entries = Vec::new();
        self.held_bytes = 0;
    }

    /// The textures created since the last call, which a frame reports as
    /// `GpuWork::texture_creations`.
    pub(crate) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.creations)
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
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    const RGBA: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    #[test]
    fn sample_attachments_are_shared_aged_and_bounded() {
        // Four times the colour bytes: 1920x1080 `Rgba8Unorm` is 8,294,400 B.
        let key = |width, height, format| AttachmentKey {
            width,
            height,
            format,
        };
        assert_eq!(key(1920, 1080, RGBA).bytes(), Some(33_177_600));
        assert_eq!(key(3840, 2160, RGBA).bytes(), Some(132_710_400));
        assert_eq!(
            key(3840, 2160, wgpu::TextureFormat::Rgba16Float).bytes(),
            Some(265_420_800)
        );

        let mut cache = SampleAttachments::new(crate::tests::support::noop_device());

        // Two passes of one size take one texture; another format takes another.
        cache.take(64, 32, RGBA).expect("fits");
        cache.take(64, 32, RGBA).expect("fits");
        assert_eq!((cache.len(), cache.take_creations()), (1, 1));
        cache
            .take(64, 32, wgpu::TextureFormat::Bgra8Unorm)
            .expect("fits");
        assert_eq!((cache.len(), cache.take_creations()), (2, 1));
        assert_eq!(cache.held_bytes(), 2 * 64 * 32 * 4 * 4);

        // An entry unused for `IDLE_EVICTION_FRAMES` frames goes.
        for _ in 0..IDLE_EVICTION_FRAMES - 1 {
            cache.end_frame();
        }
        assert_eq!(cache.len(), 2, "kept until its last idle frame");
        cache.take(64, 32, RGBA).expect("fits");
        cache.end_frame();
        assert_eq!(cache.len(), 1, "the untaken format aged out");
        assert_eq!(cache.held_bytes(), 64 * 32 * 4 * 4);
        cache.clear();

        // A creation past the cap drops idle entries, oldest first.
        cache.take(4096, 2048, RGBA).expect("128 MiB fits");
        cache.end_frame();
        cache.take(2048, 2048, RGBA).expect("64 MiB fills the cap");
        assert_eq!(cache.held_bytes(), MULTISAMPLE_ATTACHMENT_BYTES);
        cache.end_frame();
        cache.take(2048, 2048, RGBA).expect("held");
        cache.take_creations();
        cache
            .take(1024, 1024, RGBA)
            .expect("the older idle entry goes");
        assert_eq!(cache.take_creations(), 1);
        assert_eq!(cache.len(), 2, "the entry taken this frame stays");
        assert_eq!(
            cache.held_bytes(),
            (2048 * 2048 + 1024 * 1024) * 4 * 4,
            "128 MiB dropped"
        );
        // It refuses when the entries taken this frame leave no room.
        let refused = cache
            .take(4096, 2048, RGBA)
            .expect_err("taken entries are not dropped");
        assert_eq!(refused.requested, 4096 * 2048 * 4 * 4);
        assert_eq!(cache.take_creations(), 0);
        // An attachment above the cap on its own is refused at once.
        cache.end_frame();
        let hdr = cache
            .take(3840, 2160, wgpu::TextureFormat::Rgba16Float)
            .expect_err("265,420,800 B is past the cap");
        assert_eq!(hdr.requested, 265_420_800);
        assert_eq!(cache.len(), 2, "a refusal past the cap drops nothing");

        // A reclaim at `Moderate` and the transient reclaim leave none.
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut resources = crate::resources::GpuResources::new(
            crate::device::domain::DeviceDomain::new(device, queue),
        );
        for mode in [
            crate::resources::ReclaimMode::Pressure(
                flui_foundation::memory::MemoryPressureLevel::Moderate,
            ),
            crate::resources::ReclaimMode::Transient,
        ] {
            resources
                .sample_attachments_mut()
                .take(64, 64, RGBA)
                .expect("fits");
            resources.reclaim(mode, |_| {});
            assert_eq!(resources.sample_attachments_mut().len(), 0, "{mode:?}");
            assert_eq!(resources.sample_attachments_mut().held_bytes(), 0);
        }

        // Two windows of different sizes that alternate create nothing after
        // their first frames.
        cache.take_creations();
        for frame in 0..3 * IDLE_EVICTION_FRAMES {
            let size = if frame % 2 == 0 {
                (800, 600)
            } else {
                (1920, 1080)
            };
            cache.take(size.0, size.1, RGBA).expect("both fit");
            cache.end_frame();
        }
        assert_eq!(cache.take_creations(), 2);
    }
}
