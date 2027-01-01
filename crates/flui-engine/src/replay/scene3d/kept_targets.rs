//! The targets a later pass of a 3D scene reads, kept across frames: the depth
//! the translucent draws test against, and the accumulation and weight the
//! composite samples (ADR-0542 §2). A scene's passes read them within the
//! frame that wrote them, so scenes of one size share them in turn.

use crate::{
    device::samples::Samples,
    resources::{pass_attachments::AttachmentKey, small_lru::SmallLru},
};

/// The sizes of scenes whose targets are kept at once.
const KEPT_SIZES: usize = 4;
/// A depth, an accumulation target and a weight target for each size.
pub(super) const KEPT_TARGETS: usize = 3 * KEPT_SIZES;

struct KeptTarget {
    view: wgpu::TextureView,
    last_used_frame: u64,
}

/// What [`KeptTargets::take`] gives a pass.
pub(super) struct TargetLease {
    pub(super) view: wgpu::TextureView,
    /// Whether another target was let go for this one.
    pub(super) pushed_out: bool,
}

/// The kept targets, the least recently used of a full set pushed out by a
/// missing one, so a frame of several 3D viewports of different sizes makes
/// none anew.
#[derive(Default)]
pub(super) struct KeptTargets {
    entries: SmallLru<AttachmentKey, KeptTarget, KEPT_TARGETS>,
    /// The bytes of the targets dropped since the last report, pushed out or
    /// evicted, which work already submitted may still read.
    dropped: u64,
    /// The textures created since [`Self::take_creations`] last read them.
    creations: u64,
}

impl KeptTargets {
    /// The target of `px` in `format` at `samples`, used in `frame`. A colour
    /// target is one a shader samples. A full set lets go of its least recently
    /// used target for a new one.
    pub(super) fn take(
        &mut self,
        device: &wgpu::Device,
        px: (u32, u32),
        format: wgpu::TextureFormat,
        samples: Samples,
        frame: u64,
    ) -> TargetLease {
        let key = AttachmentKey {
            width: px.0,
            height: px.1,
            format,
            samples,
        };
        let pushed_out = self.entries.len() == KEPT_TARGETS
            && !self.entries.iter().any(|(held, _)| *held == key);
        // The least recently used target is the last of the iteration.
        if pushed_out && let Some((victim, _)) = self.entries.iter().last() {
            self.dropped = self.dropped.saturating_add(target_bytes(victim));
        }
        let creations = &mut self.creations;
        let entry = self.entries.get_or_insert_with(
            &key,
            || key,
            || {
                *creations = creations.saturating_add(1);
                KeptTarget {
                    view: create(device, key),
                    last_used_frame: frame,
                }
            },
        );
        entry.last_used_frame = frame;
        TargetLease {
            view: entry.view.clone(),
            pushed_out,
        }
    }

    /// Drops the targets last used before `before`; answers whether it dropped
    /// any.
    pub(super) fn evict_before(&mut self, before: u64) -> bool {
        let held = self.bytes();
        let dropped = self
            .entries
            .retain(|_, target| target.last_used_frame >= before);
        self.dropped = self
            .dropped
            .saturating_add(held.saturating_sub(self.bytes()));
        dropped
    }

    /// The frame the least recently used target was last used in.
    pub(super) fn oldest(&self) -> Option<u64> {
        self.entries
            .iter()
            .map(|(_, target)| target.last_used_frame)
            .min()
    }

    /// The bytes of the kept targets, every sample counted.
    pub(super) fn bytes(&self) -> u64 {
        self.entries
            .iter()
            .fold(0, |sum, (key, _)| sum.saturating_add(target_bytes(key)))
    }

    /// The bytes dropped since the last call.
    pub(super) fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }

    /// The textures created since the last call.
    pub(super) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.creations)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn target_bytes(key: &AttachmentKey) -> u64 {
    key.bytes().unwrap_or(u64::MAX)
}

fn create(device: &wgpu::Device, key: AttachmentKey) -> wgpu::TextureView {
    let (label, usage) = if key.format.is_depth_stencil_format() {
        ("FLUI Scene3d Depth", wgpu::TextureUsages::RENDER_ATTACHMENT)
    } else {
        (
            "FLUI Scene3d WBOIT Target",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        )
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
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
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::{super::DEPTH_FORMAT, *};

    #[test]
    fn scenes_of_a_few_sizes_make_no_target_anew() {
        let device = crate::tests::support::noop_device();
        let mut kept = KeptTargets::default();
        let take = |kept: &mut KeptTargets, px, samples, frame| {
            kept.take(&device, px, DEPTH_FORMAT, samples, frame)
                .pushed_out
        };
        for frame in 0..4 {
            assert!(!take(&mut kept, (32, 32), Samples::Four, frame));
            assert!(!take(&mut kept, (64, 48), Samples::One, frame));
        }
        assert_eq!(kept.take_creations(), 2, "one texture for each viewport");
        assert_eq!(kept.bytes(), 32 * 32 * 4 * 4 + 64 * 48 * 4);

        // Room is made for a new target alone, by what was used longest ago.
        for more in 0..KEPT_TARGETS as u32 - 2 {
            assert!(!take(&mut kept, (16 + more, 16), Samples::One, 4));
        }
        assert!(!take(&mut kept, (32, 32), Samples::Four, 5));
        assert_eq!(kept.take_dropped(), 0, "a full set that holds the target");
        assert!(take(&mut kept, (8, 8), Samples::One, 6));
        assert_eq!(kept.take_dropped(), 64 * 48 * 4);
    }

    #[test]
    fn a_target_goes_by_the_frame_that_last_used_it() {
        let device = crate::tests::support::noop_device();
        let mut kept = KeptTargets::default();
        for (size, frame) in [(8, 1), (16, 2), (8, 3)] {
            let _ = kept.take(&device, (size, size), DEPTH_FORMAT, Samples::One, frame);
        }
        assert_eq!(kept.oldest(), Some(2));
        assert!(!kept.evict_before(2), "none is older");
        assert_eq!(kept.take_dropped(), 0);
        assert!(kept.evict_before(3));
        assert_eq!((kept.oldest(), kept.take_dropped()), (Some(3), 16 * 16 * 4));
        assert!(kept.evict_before(4) && kept.is_empty());
        assert_eq!(kept.take_dropped(), 8 * 8 * 4);
    }
}
