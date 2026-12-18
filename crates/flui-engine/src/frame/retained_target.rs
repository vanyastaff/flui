//! Candidate/committed retained images (ADR-0100, superseding ADR-0087 §4).
//! Preparation never writes the previous committed image. A partial candidate
//! is seeded by an ordered copy and promoted only after the whole frame submits.
//!
//! The committed image and its spare are charged to the memory ledger in the
//! retained class (ADR-0461). A slot that goes leaves its charge here, keyed
//! by the last submission that may read it, until the presentation hands it
//! to the ledger ([`RetainedTarget::settle`]); a slot's `Drop` cannot reach
//! the ledger, so every slot leaves through [`RetainedTarget::retire`]. A
//! candidate's charge stays here while the frame draws it: a frame that
//! fails or unwinds drops the candidate without a commit, and the next
//! settle retires the charge it left.

use std::sync::Arc;

use crate::device::domain::{
    DeviceDomain, PreparedCost, PreparedPermit, SubmissionPermits, SubmissionSerial,
};
use crate::error::{Error, Result};
use crate::resources::memory::{Charge, MemoryClass, MemoryLedger};
use flui_foundation::MemoryHolderKind;

#[derive(Default)]
pub(crate) struct RetainedTarget {
    slot: Option<Slot>,
    spare: Option<Slot>,
    valid: bool,
    /// The charges of slots that went, each with the last submission that
    /// may read its image, until [`Self::settle`] hands them to the ledger.
    retiring: Vec<(SubmissionSerial, Charge)>,
    /// The charge of the candidate out for a frame, with its device: the
    /// commit moves it onto the committed slot, and a settle with no commit
    /// since retires it, the candidate being gone with its frame.
    lent: Option<(Arc<DeviceDomain>, Charge)>,
    /// Whether a commit drops the image it replaces rather than keeping it
    /// as the spare: set by critical memory pressure until a lower notice.
    spare_held_back: bool,
}

struct Slot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    domain: Arc<DeviceDomain>,
    permit: Arc<PreparedPermit>,
    /// Taken by [`RetainedTarget::retire`]; a slot dropped with it leaves
    /// its bytes counted.
    charge: Option<Charge>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        // Earlier clear/content/copy/blit submissions may still use this image.
        // Only the charge is captured; no Domain/Device ownership cycle.
        self.domain
            .retire_after_previous_submissions(smallvec::smallvec![Arc::clone(&self.permit)]);
    }
}

pub(crate) struct CandidateTarget(Slot, Option<Arc<PreparedPermit>>);

impl CandidateTarget {
    pub(crate) fn texture(&self) -> &wgpu::Texture {
        &self.0.texture
    }
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.0.view
    }

    pub(crate) fn submission_permits(&self) -> SubmissionPermits {
        let mut permits = SubmissionPermits::new();
        permits.push(Arc::clone(&self.0.permit));
        if let Some(copy_permit) = &self.1 {
            permits.push(Arc::clone(copy_permit));
        }
        permits
    }
}

impl std::fmt::Debug for RetainedTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedTarget")
            .field("size", &self.slot.as_ref().map(|slot| slot.size))
            .field("spare_size", &self.spare.as_ref().map(|slot| slot.size))
            .field("valid", &self.valid)
            .finish_non_exhaustive()
    }
}

impl RetainedTarget {
    pub(crate) fn is_valid(&self) -> bool {
        self.valid
    }
    pub(crate) fn invalidate(&mut self) {
        self.valid = false;
    }
    /// Drops both images.
    pub(crate) fn release(&mut self) {
        let slot = self.slot.take();
        let spare = self.spare.take();
        self.retire(slot);
        self.retire(spare);
        self.valid = false;
    }

    /// Drops the spare and keeps the committed image.
    pub(crate) fn release_spare(&mut self) {
        let spare = self.spare.take();
        self.retire(spare);
    }

    /// While `held_back`, a commit drops the image it replaces instead of
    /// keeping it as the spare, so between frames the window keeps one
    /// image; each frame's candidate is made anew.
    pub(crate) fn hold_back_spare(&mut self, held_back: bool) {
        self.spare_held_back = held_back;
    }

    /// Hands the charges of the slots that went to `ledger`, each released
    /// once the last submission that may read its image completes, and the
    /// charge a candidate left when its frame ended without a commit.
    pub(crate) fn settle(&mut self, ledger: &mut MemoryLedger) {
        if let Some((domain, charge)) = self.lent.take() {
            self.retiring.push((domain.last_submission(), charge));
        }
        for (after, charge) in self.retiring.drain(..) {
            ledger.retire(charge, after);
        }
    }

    /// Forgets every charge: the ledger that counted them went with the
    /// device, and the new device's never did.
    pub(crate) fn forget_charges(&mut self) {
        if let Some((_, charge)) = self.lent.take() {
            charge.forget();
        }
        for (_, charge) in self.retiring.drain(..) {
            charge.forget();
        }
        for slot in [self.slot.as_mut(), self.spare.as_mut()]
            .into_iter()
            .flatten()
        {
            if let Some(charge) = slot.charge.take() {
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

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn begin(
        &mut self,
        domain: &Arc<DeviceDomain>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        partial: bool,
        ledger: &mut MemoryLedger,
    ) -> Result<CandidateTarget> {
        let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let candidate = self.begin_encoded(domain, size, format, partial, &mut encoder, ledger)?;
        if partial {
            domain.submit(domain.prepare(encoder.finish(), candidate.submission_permits())?)?;
        }
        Ok(candidate)
    }

    pub(crate) fn begin_encoded(
        &mut self,
        domain: &Arc<DeviceDomain>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        partial: bool,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        ledger: &mut MemoryLedger,
    ) -> Result<CandidateTarget> {
        domain.poll()?;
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
        let dropped_obsolete = if !partial
            && self.slot.as_ref().is_some_and(|slot| {
                !self.valid
                    || slot.size != size
                    || slot.format != format
                    || !Arc::ptr_eq(&slot.domain, domain)
            }) {
            let obsolete = self.slot.take();
            self.retire(obsolete);
            self.valid = false;
            true
        } else {
            false
        };
        // Validate the committed source before taking ownership of the spare:
        // a stale partial plan must leave both live allocations intact for retry.
        if partial {
            let source = self.slot.as_ref().ok_or(Error::MissingRetainedSource)?;
            if !Arc::ptr_eq(&source.domain, domain) {
                return Err(Error::DeviceDomainMismatch);
            }
            if !self.valid || source.size != size || source.format != format {
                return Err(Error::MissingRetainedSource);
            }
        }
        // Only a submitted previous candidate becomes spare. All subsequent
        // writes are ordered on the same queue, never to the committed image.
        let spare = self.spare.take();
        let reusable = match spare {
            Some(slot)
                if slot.size == size
                    && slot.format == format
                    && Arc::ptr_eq(&slot.domain, domain) =>
            {
                Some(slot)
            }
            other => {
                self.retire(other);
                None
            }
        };
        // Discarded incompatible spare or obsolete slot may have registered an
        // already-ready retirement callback; offer nonblocking progress before
        // fresh admission.
        if reusable.is_none() || dropped_obsolete {
            domain.poll()?;
        }
        self.settle(ledger);
        let mut slot = if let Some(slot) = reusable {
            slot
        } else {
            let permit = domain.reserve(PreparedCost::objects(2))?;
                let texture = domain.device().create_texture(&wgpu::TextureDescriptor {
                    label: Some("FLUI Candidate Frame Target"),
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
                Slot {
                    texture,
                    view,
                    size,
                    format,
                    domain: Arc::clone(domain),
                    permit,
                    charge: Some(ledger.charge(
                        MemoryHolderKind::RetainedImages,
                        MemoryClass::Retained,
                        bytes,
                    )),
                }
        };
        // The candidate's charge stays with the target while its frame runs.
        self.lent = slot
            .charge
            .take()
            .map(|charge| (Arc::clone(domain), charge));
        let source = if partial { self.slot.as_ref() } else { None };
        let candidate = CandidateTarget(slot, source.map(|source| Arc::clone(&source.permit)));
        if let Some(source) = source {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &source.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: candidate.texture(),
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
            );
        }
        Ok(candidate)
    }

    /// Commits `candidate`; the image it replaces becomes the spare when it
    /// matches, and goes otherwise.
    pub(crate) fn commit(&mut self, candidate: CandidateTarget) {
        let mut committed = candidate.0;
        if let Some((_, charge)) = self.lent.take() {
            committed.charge = Some(charge);
        }
        let replaced = self.slot.replace(committed);
        let current = self.slot.as_ref().expect("BUG: slot just inserted");
        let (spare, gone) = match replaced {
            Some(old)
                if !self.spare_held_back
                    && old.size == current.size
                    && old.format == current.format
                    && Arc::ptr_eq(&old.domain, &current.domain) =>
            {
                (Some(old), None)
            }
            other => (None, other),
        };
        let previous_spare = std::mem::replace(&mut self.spare, spare);
        self.retire(previous_spare);
        self.retire(gone);
        self.valid = true;
    }

    #[cfg(test)]
    pub(crate) fn texture(&self) -> Option<&wgpu::Texture> {
        self.slot.as_ref().map(|slot| &slot.texture)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn commit_drops_incompatible_replaced_slot_instead_of_parking_in_spare() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("RetainedTarget spare compat")
        else {
            return;
        };
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let ledger = &mut MemoryLedger::default();

        let mut enc1 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c1 = target
            .begin_encoded(&domain, (64, 64), format, false, &mut enc1, ledger)
            .expect("first candidate");
        target.commit(c1);
        assert!(target.spare.is_none());

        // Same size/format: replaced slot is reusable and parked in spare.
        let mut enc2 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c2 = target
            .begin_encoded(&domain, (64, 64), format, false, &mut enc2, ledger)
            .expect("second candidate");
        target.commit(c2);
        assert!(
            target.spare.is_some(),
            "same-size replaced slot stays reusable in spare"
        );

        // Different size: begin c3 at 128x64, then put a 64x64 slot back in place
        // before committing c3 so commit() itself receives an incompatible replaced slot.
        let mut enc3 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c3 = target
            .begin_encoded(&domain, (128, 64), format, false, &mut enc3, ledger)
            .expect("resized candidate");
        assert!(
            !target.is_valid(),
            "dropping incompatible slot in begin_encoded must also clear valid"
        );
        let mut enc4 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c4 = target
            .begin_encoded(&domain, (64, 64), format, false, &mut enc4, ledger)
            .expect("old-size candidate");
        target.commit(c4);
        target.commit(c3);
        assert!(
            target.spare.is_none(),
            "incompatible old-size slot replaced in commit() must not be parked in spare"
        );
    }

    /// The retained class of a target whose images are `(w, h)` Rgba16Float.
    fn float_bytes(w: u64, h: u64) -> u64 {
        w * h * 8
    }

    /// Red-check: release a slot's charge in `RetainedTarget::retire` instead
    /// of keeping it beside its submission, and the bytes are gone while the
    /// queue still holds the work that reads the image.
    #[test]
    fn a_dropped_target_keeps_its_charge_until_its_submissions_retire() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let ledger = &mut MemoryLedger::default();
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba16Float;
        let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let candidate = target
            .begin_encoded(&domain, (64, 32), format, false, &mut encoder, ledger)
            .expect("a candidate");
        let permits = candidate.submission_permits();
        domain
            .submit(
                domain
                    .prepare(encoder.finish(), permits)
                    .expect("the frame prepares"),
            )
            .expect("the frame submits");
        target.commit(candidate);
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

        domain.poll().expect("the queue answers");
        ledger.sweep(domain.completed_submission(), domain.last_submission());
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 0);
    }

    /// A frame that fails or unwinds after its candidate was made drops the
    /// candidate without a commit: its charge is retired at the next settle,
    /// and the committed image keeps its own.
    ///
    /// Red-check: leave the candidate's charge on its slot (no `lent`), and
    /// the dropped candidate's bytes stay counted after the sweep.
    #[test]
    fn a_candidate_dropped_without_a_commit_releases_its_charge() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let ledger = &mut MemoryLedger::default();
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba16Float;
        let begin = |target: &mut RetainedTarget, ledger: &mut MemoryLedger| {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
            target
                .begin_encoded(&domain, (64, 32), format, false, &mut encoder, ledger)
                .expect("a candidate")
        };
        let committed = begin(&mut target, ledger);
        target.commit(committed);
        for (row, end) in [
            ("a failed frame", (|candidate| drop(candidate)) as fn(CandidateTarget)),
            ("an unwound frame", |candidate| {
                let unwound = flui_foundation::panic::catch(move || {
                    let _candidate = candidate;
                    panic!("the frame unwinds");
                });
                let Err(caught) = unwound;
                flui_foundation::panic::discard_payload(caught.into_payload());
            }),
        ] {
            let candidate = begin(&mut target, ledger);
            assert_eq!(
                ledger.class_bytes(MemoryClass::Retained),
                2 * float_bytes(64, 32),
                "{row}: the committed image and the candidate"
            );
            end(candidate);
            target.settle(ledger);
            domain.poll().expect("the queue answers");
            ledger.sweep(domain.completed_submission(), domain.last_submission());
            assert_eq!(
                ledger.class_bytes(MemoryClass::Retained),
                float_bytes(64, 32),
                "{row}: only the committed image is counted"
            );
        }
    }

    /// While critical pressure holds the spare back, a commit drops the
    /// image it replaces: between frames the window keeps one image.
    ///
    /// Red-check: ignore `spare_held_back` in `commit`, and two images stay.
    #[test]
    fn a_held_back_spare_is_not_kept_after_a_commit() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let ledger = &mut MemoryLedger::default();
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let image = 64 * 32 * 4;
        let frame = |target: &mut RetainedTarget, ledger: &mut MemoryLedger| {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
            let candidate = target
                .begin_encoded(&domain, (64, 32), format, false, &mut encoder, ledger)
                .expect("a candidate");
            target.commit(candidate);
            target.settle(ledger);
            domain.poll().expect("the queue answers");
            ledger.sweep(domain.completed_submission(), domain.last_submission());
            ledger.class_bytes(MemoryClass::Retained)
        };
        assert_eq!(frame(&mut target, ledger), image);
        assert_eq!(frame(&mut target, ledger), 2 * image, "a spare is kept");
        target.release_spare();
        target.hold_back_spare(true);
        assert_eq!(frame(&mut target, ledger), image, "no spare under pressure");
        assert_eq!(frame(&mut target, ledger), image);
        target.hold_back_spare(false);
        assert_eq!(frame(&mut target, ledger), 2 * image, "a lower notice");
    }

    /// Red-check: put back a byte cap on `PreparedCost` at 256 MiB and the
    /// last reservation is refused.
    #[test]
    fn a_4k_rgba16float_window_is_admitted_above_the_old_256_mib_prepared_cap() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = Arc::new(DeviceDomain::new(device, queue));
        let ledger = &mut MemoryLedger::default();
        let mut target = RetainedTarget::default();
        let format = wgpu::TextureFormat::Rgba16Float;
        let size = (3840, 2160);
        // Commit twice: the committed image and its spare, 2 x 63.3 MiB.
        for _ in 0..2 {
            let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
            let candidate = target
                .begin_encoded(&domain, size, format, false, &mut encoder, ledger)
                .expect("a 4K float candidate");
            target.commit(candidate);
        }
        // The next frame's candidate reuses the spare beside the committed
        // image, and its layers lend three full-window float targets more:
        // 5 x 63.3 MiB, above the 256 MiB the device's byte cap held.
        let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let candidate = target
            .begin_encoded(&domain, size, format, false, &mut encoder, ledger)
            .expect("the third candidate");
        let mut resources = crate::resources::GpuResources::new(Arc::clone(&domain));
        resources
            .admit_foreground_target(size, 3)
            .expect("three full-window layer targets are admitted");
        assert_eq!(
            ledger.class_bytes(MemoryClass::Retained),
            2 * float_bytes(3840, 2160)
        );
        assert!(5 * float_bytes(3840, 2160) > 256 * 1024 * 1024);
        target.commit(candidate);
    }

    /// The engine's whole past four budgets refuses the frame that asks for
    /// more, with a typed error naming the bytes and the limit.
    ///
    /// Red-check: drop the ledger's admission from
    /// `GpuResources::admit_foreground_target`, and the 8 MiB target is
    /// admitted under a 1 MiB budget.
    #[test]
    fn a_foreground_target_past_the_hard_limit_refuses_the_frame() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut resources =
            crate::resources::GpuResources::new(DeviceDomain::new(device, queue));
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
