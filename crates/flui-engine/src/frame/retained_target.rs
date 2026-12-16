//! Candidate/committed retained images (ADR-0100, superseding ADR-0087 §4).
//! Preparation never writes the previous committed image. A partial candidate
//! is seeded by an ordered copy and promoted only after the whole frame submits.

use std::sync::Arc;

use crate::device::domain::{DeviceDomain, PreparedCost, PreparedPermit, SubmissionPermits};
use crate::error::{Error, Result};

#[derive(Default)]
pub(crate) struct RetainedTarget {
    slot: Option<Slot>,
    spare: Option<Slot>,
    valid: bool,
}

struct Slot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    domain: Arc<DeviceDomain>,
    permit: Arc<PreparedPermit>,
    bytes: usize,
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
            .finish()
    }
}

impl RetainedTarget {
    pub(crate) fn is_valid(&self) -> bool {
        self.valid
    }
    pub(crate) fn invalidate(&mut self) {
        self.valid = false;
    }
    pub(crate) fn release(&mut self) {
        self.slot = None;
        self.spare = None;
        self.valid = false;
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn begin(
        &mut self,
        domain: &Arc<DeviceDomain>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        partial: bool,
    ) -> Result<CandidateTarget> {
        let mut encoder = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let candidate = self.begin_encoded(domain, size, format, partial, &mut encoder)?;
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
        let bytes = (size.0.div_ceil(block_width) as usize)
            .checked_mul(size.1.div_ceil(block_height) as usize)
            .and_then(|blocks| blocks.checked_mul(block_bytes))
            .ok_or(Error::PreparedResourceOverflow)?;
        let dropped_obsolete = if !partial
            && self.slot.as_ref().is_some_and(|slot| {
                !self.valid
                    || slot.size != size
                    || slot.format != format
                    || !Arc::ptr_eq(&slot.domain, domain)
            }) {
            self.slot = None;
            self.valid = false;
            true
        } else {
            false
        };
        // Validate the committed source before taking ownership of the spare:
        // a stale partial plan must leave both live allocations intact for retry.
        let source = if partial {
            let source = self.slot.as_ref().ok_or(Error::MissingRetainedSource)?;
            if !Arc::ptr_eq(&source.domain, domain) {
                return Err(Error::DeviceDomainMismatch);
            }
            if !self.valid || source.size != size || source.format != format {
                return Err(Error::MissingRetainedSource);
            }
            Some(source)
        } else {
            None
        };
        // Only a submitted previous candidate becomes spare. All subsequent
        // writes are ordered on the same queue, never to the committed image.
        let reusable = self.spare.take().filter(|slot| {
            slot.size == size && slot.format == format && Arc::ptr_eq(&slot.domain, domain)
        });
        // Discarded incompatible spare or obsolete slot may have registered an
        // already-ready retirement callback; offer nonblocking progress before
        // fresh admission.
        if reusable.is_none() || dropped_obsolete {
            domain.poll()?;
        }
        let previous_bytes = self
            .slot
            .as_ref()
            .filter(|slot| Arc::ptr_eq(&slot.domain, domain))
            .map_or(0, |slot| slot.bytes);
        domain.check_footprint(PreparedCost {
            gpu_bytes: bytes
                .checked_add(previous_bytes)
                .ok_or(Error::PreparedResourceOverflow)?,
            cpu_bytes: 0,
            objects: if previous_bytes == 0 { 2 } else { 4 },
        })?;
        let candidate = CandidateTarget(
            if let Some(slot) = reusable {
                slot
            } else {
                let permit = domain.reserve(PreparedCost {
                    gpu_bytes: bytes,
                    cpu_bytes: 0,
                    objects: 2,
                })?;
                encoder.count_texture_creations(1);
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
                    bytes,
                }
            },
            source.map(|source| Arc::clone(&source.permit)),
        );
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

    pub(crate) fn commit(&mut self, candidate: CandidateTarget) {
        let replaced = self.slot.replace(candidate.0);
        let current = self.slot.as_ref().expect("BUG: slot just inserted");
        self.spare = replaced.filter(|old| {
            old.size == current.size
                && old.format == current.format
                && Arc::ptr_eq(&old.domain, &current.domain)
        });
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

        let mut enc1 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c1 = target
            .begin_encoded(&domain, (64, 64), format, false, &mut enc1)
            .expect("first candidate");
        target.commit(c1);
        assert!(target.spare.is_none());

        // Same size/format: replaced slot is reusable and parked in spare.
        let mut enc2 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c2 = target
            .begin_encoded(&domain, (64, 64), format, false, &mut enc2)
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
            .begin_encoded(&domain, (128, 64), format, false, &mut enc3)
            .expect("resized candidate");
        assert!(
            !target.is_valid(),
            "dropping incompatible slot in begin_encoded must also clear valid"
        );
        let mut enc4 = crate::frame::encoder::FrameEncoder::new(domain.device(), None);
        let c4 = target
            .begin_encoded(&domain, (64, 64), format, false, &mut enc4)
            .expect("old-size candidate");
        target.commit(c4);
        target.commit(c3);
        assert!(
            target.spare.is_none(),
            "incompatible old-size slot replaced in commit() must not be parked in spare"
        );
    }
}
