//! The retained image of a presentation slot, drawn in place (ADR-0464 §1,
//! superseding ADR-0100's candidate copy). A slot holds one, and a second only
//! where the image is itself what is shown (ADR-0554 §5): the one shown stands
//! until another, of a new size or in place of one a late fault may name, holds
//! a frame.
//!
//! A retained frame draws directly into its one retained image inside the
//! frame's single submission. `valid` is cleared immediately before
//! submission and restored only once the frame's error-scope verdict holds no
//! fault (ADR-0464 §2), so a pre-submission failure leaves the previous image
//! intact and any post-submission fault forces a full redraw on the next
//! frame.
//!
//! The retained image is charged to the memory ledger in the retained class
//! (ADR-0461). A slot that goes leaves its charge here, keyed by the last
//! submission that may read it, until the presentation hands it to the ledger
//! ([`RetainedTarget::settle`]); a slot's `Drop` cannot reach the ledger, so
//! every slot leaves through [`RetainedTarget::retire`].

use std::sync::Arc;

use crate::device::domain::{DeviceDomain, PreparedCost, PreparedPermit, SubmissionSerial};
use crate::error::{Error, Result};
use crate::record::batches::FillRoute;
use crate::resources::memory::{Charge, MemoryClass, MemoryLedger};
use flui_foundation::{FrameStamp, MemoryHolderKind};

#[derive(Default)]
pub(crate) struct RetainedTarget {
    slot: Option<Slot>,
    /// Whether the image is itself what the presentation shows, with no copy of it presented
    /// (ADR-0554 §5): it is then not let go before another holds a frame.
    is_shown_itself: bool,
    /// The image shown while the one in `slot` holds no frame yet; only of a target that
    /// [is shown itself](Self::shown_itself). A browser tells of a fault after the frame commits, so
    /// there it goes before the one that follows it is known to be whole.
    standing: Option<Slot>,
    valid: bool,
    /// Stamp of the frame that last committed pixels into this retained image
    /// (ADR-0472 §2); cleared whenever `valid` is cleared.
    last_frame: Option<FrameStamp>,
    /// How the image's fills are drawn, which a partial frame follows
    /// (ADR-0515 §2).
    fills: FillRoute,
    /// The charges of slots that went, each with the last submission that
    /// may read its image, until [`Self::settle`] hands them to the ledger.
    retiring: Vec<(SubmissionSerial, Charge)>,
}

struct Slot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    domain: Arc<DeviceDomain>,
    permit: Arc<PreparedPermit>,
    /// Whether a frame committed into the image.
    has_frame: bool,
    /// Whether a fault told late may name the image itself, so that no other frame is drawn into
    /// it.
    is_suspect: bool,
    /// Taken by [`RetainedTarget::retire`]; a slot dropped with it leaves
    /// its bytes counted.
    charge: Option<Charge>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        // Earlier clear/content/copy/blit submissions may still use this image.
        // Only the permit is captured; no Domain/Device ownership cycle.
        self.domain
            .retire_after_previous_submissions(smallvec::smallvec![Arc::clone(&self.permit)]);
    }
}

impl std::fmt::Debug for RetainedTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedTarget")
            .field("size", &self.slot.as_ref().map(|slot| slot.size))
            .field("valid", &self.valid)
            .finish_non_exhaustive()
    }
}

impl RetainedTarget {
    /// A target whose image is itself what the presentation shows
    /// ([`Self::shown`]). A fault does not drop it: what a fault left in it
    /// is shown until the next frame, which draws it whole.
    pub(crate) fn shown_itself() -> Self {
        Self {
            is_shown_itself: true,
            ..Self::default()
        }
    }

    /// The image to show, of a target that [is shown itself](Self::shown_itself): the last one a
    /// frame committed into, of the size before a resize until a frame of the new one commits.
    pub(crate) fn shown(&self) -> Option<&wgpu::TextureView> {
        self.standing
            .as_ref()
            .or(self.slot.as_ref())
            .filter(|slot| slot.has_frame)
            .map(|slot| &slot.view)
    }

    /// Settles a frame the device refused. The image goes, since an object
    /// wgpu returned invalid may live in it. Where it is itself what is
    /// shown, only one no frame committed into goes, and the image shown
    /// before it is back.
    pub(crate) fn fault(&mut self) {
        if !self.is_shown_itself {
            self.release();
            return;
        }
        self.invalidate();
        if self.slot.as_ref().is_some_and(|slot| !slot.has_frame) {
            let refused = self.slot.take();
            self.retire(refused);
            self.slot = self.standing.take();
        }
    }

    /// Settles a fault told after its frame committed, as a browser tells
    /// it. An image held may be what the device refused, and it is all there is to show, so the
    /// next frame is drawn into another.
    pub(crate) fn late_fault(&mut self) {
        if !self.is_shown_itself {
            self.release();
            return;
        }
        self.invalidate();
        for slot in [self.slot.as_mut(), self.standing.as_mut()]
            .into_iter()
            .flatten()
        {
            slot.is_suspect = true;
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.valid
    }

    pub(crate) fn invalidate(&mut self) {
        self.valid = false;
        self.last_frame = None;
    }

    /// Marks the retained image valid after the frame's error-scope verdict
    /// reports no fault (ADR-0464 §2), its fills drawn by `fills`.
    pub(crate) fn commit(&mut self, fills: FillRoute) {
        let slot = (self.slot.as_mut())
            .expect("BUG: committing a retained frame requires an allocated slot");
        slot.has_frame = true;
        let replaced = self.standing.take();
        self.retire(replaced);
        self.valid = true;
        self.fills = fills;
    }

    /// How the fills of the retained image are drawn.
    pub(crate) fn fills(&self) -> FillRoute {
        self.fills
    }

    /// Records the stamp of the frame whose pixels are held in this valid
    /// retained image (ADR-0472 §2).
    pub(crate) fn set_frame(&mut self, frame: FrameStamp) {
        if self.valid {
            self.last_frame = Some(frame);
        }
    }

    /// The valid retained texture, its working format, its size, and the stamp
    /// of the frame that last drew it (ADR-0472 §2); `None` when no valid
    /// retained image is held.
    pub(crate) fn snapshot_source(
        &self,
    ) -> Option<(&wgpu::Texture, wgpu::TextureFormat, (u32, u32), FrameStamp)> {
        if !self.valid {
            return None;
        }
        let slot = self.slot.as_ref()?;
        let frame = self.last_frame?;
        Some((&slot.texture, slot.format, slot.size, frame))
    }

    /// Drops the retained image, one that stands for it included.
    pub(crate) fn release(&mut self) {
        for slot in [self.slot.take(), self.standing.take()] {
            self.retire(slot);
        }
        self.valid = false;
        self.last_frame = None;
    }

    /// Hands the charges of slots that went to `ledger`, each released once
    /// the last submission that may read its image completes.
    pub(crate) fn settle(&mut self, ledger: &mut MemoryLedger) {
        for (after, charge) in self.retiring.drain(..) {
            ledger.retire(charge, after);
        }
    }

    /// Forgets every charge: the ledger that counted them went with the
    /// device, and the new device's never did.
    pub(crate) fn forget_charges(&mut self) {
        for (_, charge) in self.retiring.drain(..) {
            charge.forget();
        }
        for slot in [self.slot.as_mut(), self.standing.as_mut()] {
            if let Some(charge) = slot.and_then(|slot| slot.charge.take()) {
                charge.forget();
            }
        }
    }

    /// Drops `slot`, keeping its charge until the submissions made so far,
    /// which may read its image, complete.
    fn retire(&mut self, slot: Option<Slot>) {
        let Some(mut slot) = slot else {
            return;
        };
        if let Some(charge) = slot.charge.take() {
            self.retiring.push((slot.domain.last_submission(), charge));
        }
    }

    /// Prepares the single retained image for a full or partial frame in place
    /// (ADR-0464 §1).
    ///
    /// A partial frame requires a valid existing slot of matching size, format
    /// and device domain. A full frame reuses a matching slot in place without
    /// clearing `valid` yet, or allocates a fresh slot after retiring any
    /// incompatible one.
    pub(crate) fn prepare(
        &mut self,
        domain: &Arc<DeviceDomain>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        partial: bool,
        encoder: &mut crate::device::encoder::FrameEncoder,
        ledger: &mut MemoryLedger,
    ) -> Result<(&wgpu::TextureView, &wgpu::Texture, Arc<PreparedPermit>)> {
        domain.poll();
        let limit = domain.device().limits().max_texture_dimension_2d;
        for dimension in <[u32; 2]>::from(size) {
            if dimension == 0 || dimension > limit {
                return Err(Error::PreparedResourceLimit {
                    resource: "retained target dimension",
                    requested: dimension as usize,
                    limit: limit as usize,
                });
            }
        }
        let (block_width, block_height) = format.block_dimensions();
        let block_bytes = format
            .block_copy_size(None)
            .ok_or(Error::PreparedResourceOverflow)? as usize;
        let bytes = u64::from(size.0.div_ceil(block_width))
            .checked_mul(u64::from(size.1.div_ceil(block_height)))
            .and_then(|blocks| blocks.checked_mul(block_bytes as u64))
            .ok_or(Error::PreparedResourceOverflow)?;

        if partial {
            let source = self.slot.as_ref().ok_or(Error::MissingRetainedSource)?;
            if !Arc::ptr_eq(&source.domain, domain) {
                return Err(Error::DeviceDomainMismatch);
            }
            if !self.valid || source.size != size || source.format != format {
                return Err(Error::MissingRetainedSource);
            }
            self.settle(ledger);
            let slot = self.slot.as_ref().expect("BUG: slot checked above");
            return Ok((&slot.view, &slot.texture, Arc::clone(&slot.permit)));
        }

        let fits = |slot: &Slot| {
            !slot.is_suspect
                && slot.size == size
                && slot.format == format
                && Arc::ptr_eq(&slot.domain, domain)
        };
        if !self.slot.as_ref().is_some_and(fits)
            && let Some(obsolete) = self.slot.take()
        {
            self.valid = false;
            if self.is_shown_itself && obsolete.has_frame {
                // Nothing stood before it: the frame it holds let that go.
                self.standing = Some(obsolete);
            } else {
                self.retire(Some(obsolete));
            }
            domain.poll();
        }
        if self.slot.is_none() {
            // Of a target resized there and back, a frame between refused its image included.
            self.slot = self.standing.take_if(|standing| fits(standing));
        }
        self.settle(ledger);
        if self.slot.is_none() {
            let permit = domain.reserve(PreparedCost::objects(2))?;
            encoder.count_texture_creations(1);
            let texture = domain.device().create_texture(&wgpu::TextureDescriptor {
                label: Some("FLUI Retained Frame Target"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.slot = Some(Slot {
                texture,
                view,
                size,
                format,
                domain: Arc::clone(domain),
                permit,
                has_frame: false,
                is_suspect: false,
                charge: Some(ledger.charge(
                    MemoryHolderKind::RetainedImages,
                    MemoryClass::Retained,
                    bytes,
                )),
            });
        }

        let slot = self.slot.as_ref().expect("BUG: slot exists after prepare");
        Ok((&slot.view, &slot.texture, Arc::clone(&slot.permit)))
    }

    pub(crate) fn texture(&self) -> Option<&wgpu::Texture> {
        self.slot.as_ref().map(|slot| &slot.texture)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    /// The retained class of a target whose image is `(w, h)` Rgba16Float.
    fn float_bytes(w: u64, h: u64) -> u64 {
        w * h * 8
    }

    #[test]
    fn single_slot_reuses_in_place_and_rejects_mismatched_partial() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let ledger = &mut MemoryLedger::default();

        // Partial before any valid frame is refused.
        let mut enc0 = crate::device::encoder::FrameEncoder::new(domain.device(), None);
        assert!(matches!(
            target.prepare(&domain, (64, 64), format, true, &mut enc0, ledger),
            Err(Error::MissingRetainedSource)
        ));

        // First full frame creates one image and copies nothing.
        let mut enc1 = crate::device::encoder::FrameEncoder::new(domain.device(), None);
        let (_, tex1, _) = target
            .prepare(&domain, (64, 64), format, false, &mut enc1, ledger)
            .expect("first full frame");
        let tex1 = tex1.clone();
        assert_eq!(enc1.work().texture_creations, 1);
        assert_eq!(enc1.work().texture_copies, 0);
        target.commit(FillRoute::Tiles);
        assert!(target.is_valid());
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 64 * 64 * 4);

        // Partial frame reuses the same texture with zero creations and zero copies.
        let mut enc2 = crate::device::encoder::FrameEncoder::new(domain.device(), None);
        let (_, tex2, _) = target
            .prepare(&domain, (64, 64), format, true, &mut enc2, ledger)
            .expect("partial frame reuses slot");
        assert_eq!(tex2, &tex1);
        assert_eq!(enc2.work().texture_creations, 0);
        assert_eq!(enc2.work().texture_copies, 0);
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 64 * 64 * 4);

        // Mismatched partial size is refused without dropping the live slot.
        let mut enc3 = crate::device::encoder::FrameEncoder::new(domain.device(), None);
        assert!(matches!(
            target.prepare(&domain, (128, 64), format, true, &mut enc3, ledger),
            Err(Error::MissingRetainedSource)
        ));
        assert!(target.is_valid());

        // Resized full frame retires the old slot, clears valid, and creates a new one.
        let mut enc4 = crate::device::encoder::FrameEncoder::new(domain.device(), None);
        let (_, tex4, _) = target
            .prepare(&domain, (128, 64), format, false, &mut enc4, ledger)
            .expect("resized full frame");
        assert_ne!(tex4, &tex1);
        assert!(!target.is_valid());
        assert_eq!(enc4.work().texture_creations, 1);
    }

    /// Red-check: release a slot's charge at once in `RetainedTarget::settle`
    /// instead of retiring it behind its submission, and the bytes are gone while the
    /// queue still holds the work that reads the image.
    /// ```diff
    /// src/frame/retained_target.rs
    /// -            ledger.retire(charge, after);
    /// +            ledger.release(charge);
    /// ```
    #[test]
    fn a_dropped_target_keeps_its_charge_until_its_submissions_retire() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let ledger = &mut MemoryLedger::default();
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba16Float;
        let mut encoder = crate::device::encoder::FrameEncoder::new(domain.device(), None);
        let (_, _, permit) = target
            .prepare(&domain, (64, 32), format, false, &mut encoder, ledger)
            .expect("a retained slot");
        domain
            .submit(
                domain
                    .prepare(encoder.finish(), vec![permit])
                    .expect("the frame prepares"),
            )
            .expect("the frame submits");
        target.commit(FillRoute::Tiles);
        assert_eq!(
            ledger.class_bytes(MemoryClass::Retained),
            float_bytes(64, 32)
        );

        target.release();
        target.settle(ledger);
        ledger.sweep(domain.completed_submission(), domain.last_submission());
        assert_eq!(
            ledger.class_bytes(MemoryClass::Retained),
            float_bytes(64, 32),
            "the submitted frame may still read the dropped image"
        );

        domain.poll();
        ledger.sweep(domain.completed_submission(), domain.last_submission());
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 0);
    }

    /// A 256 MiB byte cap on `PreparedCost` would refuse the last reservation.
    #[test]
    fn a_4k_rgba16float_window_is_admitted_above_the_old_256_mib_prepared_cap() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let ledger = &mut MemoryLedger::default();
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba16Float;
        let size = (3840, 2160);
        // Single retained image (63.3 MiB) reused in place across frames.
        for _ in 0..2 {
            let mut encoder = crate::device::encoder::FrameEncoder::new(domain.device(), None);
            target
                .prepare(&domain, size, format, false, &mut encoder, ledger)
                .expect("a 4K float retained target");
            target.commit(FillRoute::Tiles);
        }
        // The retained image plus four full-window layer targets: 5 x 63.3 MiB,
        // above the 256 MiB the device's old byte cap held.
        let mut resources = crate::resources::GpuResources::new(Arc::clone(&domain));
        resources
            .admit_foreground_target(size, 4)
            .expect("four full-window layer targets are admitted");
        assert_eq!(
            ledger.class_bytes(MemoryClass::Retained),
            float_bytes(3840, 2160)
        );
        assert!(5 * float_bytes(3840, 2160) > 256 * 1024 * 1024);
    }

    /// The engine's whole past four budgets refuses the frame that asks for
    /// more, with a typed error naming the bytes and the limit.
    ///
    /// Red-check: drop the ledger's admission from
    /// `GpuResources::admit_foreground_target`, and the 8 MiB target is
    /// admitted under a 1 MiB budget.
    /// ```diff
    /// src/resources.rs
    /// -        self.memory.admit("foreground attachment bytes", bytes)?;
    /// ```
    #[test]
    fn a_foreground_target_past_the_hard_limit_refuses_the_frame() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut resources = crate::resources::GpuResources::new(DeviceDomain::new(device, queue));
        resources.memory.set_explicit_budget(Some(1024 * 1024));
        let refused = resources.admit_foreground_target((1024, 1024), 1);
        assert!(
            matches!(
                refused,
                Err(Error::PreparedResourceLimit {
                    resource: "foreground attachment bytes",
                    requested: 8_388_608,
                    limit: 4_194_304,
                })
            ),
            "{refused:?}"
        );
        assert!(
            resources.admit_foreground_target((256, 256), 1).is_ok(),
            "a target below the limit is admitted"
        );
    }
}
