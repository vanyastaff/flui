//! What a context does with a frame whose work the device refused
//! (ADR-0460 §2): the objects such a frame made may be invalid, and they live
//! only in what the painter and the slot's external textures hold, so both
//! are let go before the frame returns its [`Error::Gpu`].

use flui_foundation::{GpuFault, memory::MemoryPressureLevel, panic::FirstPanic};

use crate::{
    error::{Error, Result},
    executor::{RasterBackend, SlotId},
    gpu_context::GpuContext,
    painter::FramePainter,
};

impl GpuContext {
    /// Puts `slot`'s external textures on the device under an error window
    /// of their own, and answers whether it wrote to the queue. A window
    /// slot's uploads run before its frame protocol opens the frame's
    /// window, so an allocation the device refuses there would otherwise be
    /// logged and fail a later frame as a stranger's `Validation`.
    ///
    /// # Errors
    /// [`Error::Gpu`] with the first fault the uploads raised: the slot's
    /// allocations are let go, so the next frame uploads them again.
    pub(super) fn prepare_textures_watched(&mut self, slot: SlotId) -> Result<bool> {
        let window = self.domain.frame_errors().open();
        let wrote = self.prepare_textures(slot);
        #[cfg(test)]
        if let Some(fault) = self.faults.take_upload_fault() {
            let _recorded = self.domain.frame_errors().inject(fault);
        }
        let Some(captured) = window.close() else {
            return Ok(wrote);
        };
        if wrote {
            self.flush_texture_writes();
        }
        self.after_fault(slot, captured.fault);
        Err(Error::from(captured))
    }

    /// Lets go of `painter`, whose frame the device refused, as of a painter
    /// whose frame unwound: its caches, atlas and recordings go and its
    /// pipelines stay for the next painter (ADR-0305 §7). A panic in the drop
    /// joins `caught`.
    pub(super) fn reset_faulted_painter(
        &mut self,
        slot: SlotId,
        painter: Box<FramePainter>,
        caught: &mut FirstPanic,
        fault: GpuFault,
    ) {
        self.keep_pipelines(painter, caught);
        let _settled = caught.contain(|| self.after_fault(slot, fault));
    }

    /// The fault of a frame of `slot` that unwound, when one was captured,
    /// answered as [`Self::reset_faulted_painter`] answers a refused frame.
    /// The painter is already let go by the unwind; the fault stays for the
    /// executor to take (`RasterBackend::take_unwound_fault`).
    pub(super) fn after_unwound_fault(&mut self, slot: SlotId, caught: &mut FirstPanic) {
        if let Some(fault) = self.domain.frame_errors().unwound() {
            let _settled = caught.contain(|| self.after_fault(slot, fault));
        }
    }

    /// Runs once the painter is back or let go, on every exit of a refused
    /// frame: `slot`'s external textures leave the device, since an upload of
    /// theirs may be what the device refused, and a frame out of memory also
    /// gives back what `Critical` pressure does (ADR-0461 §4).
    fn after_fault(&mut self, slot: SlotId, fault: GpuFault) {
        if let Some(kept) = self
            .slots
            .get_mut(slot)
            .and_then(|record| record.textures.as_mut())
        {
            kept.leave_device();
        }
        if fault == GpuFault::OutOfMemory {
            #[cfg(test)]
            {
                self.faults.critical_reclaims += 1;
            }
            RasterBackend::reclaim(self, MemoryPressureLevel::Critical);
        }
    }
}
