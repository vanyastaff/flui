//! What a context does with a frame whose work the device refused
//! (ADR-0460 §2): the objects such a frame made may be invalid, and they live
//! only in what the painter and the slot's external textures hold, so both
//! are let go before the frame returns its [`Error::Gpu`].

use flui_foundation::{GpuFault, memory::MemoryPressureLevel, panic::FirstPanic};

use crate::{
    blit::SurfaceBlitter,
    error::{Error, Result},
    executor::SlotId,
    gpu_context::GpuContext,
    painter::FramePainter,
};

/// What a slot's frame made ready before its frame protocol opens the
/// frame's window ([`GpuContext::prepare_frame`]).
pub(super) struct PreparedFrame {
    /// Whether the slot's uploads wrote to the queue.
    pub(super) wrote: bool,
    pub(super) painter: Box<FramePainter>,
    pub(super) blit: SurfaceBlitter,
}

impl GpuContext {
    /// Makes a frame of `slot` ready under an error window of its own: the
    /// slot's external textures are put on the device, and the painter and the
    /// blitter are checked out, made when none is kept. All of it runs before
    /// the frame protocol opens the frame's window, so an allocation the
    /// device refused here would otherwise be logged and fail a later frame
    /// as a stranger's `Validation`.
    ///
    /// A panic of the steps is resumed after the slot's textures left the
    /// device when the window caught a fault, which is kept for the executor
    /// (`RasterBackend::take_unwound_fault`).
    ///
    /// # Errors
    /// [`Error::Gpu`] with the first fault the steps raised: the painter
    /// and the blitter are dropped, since what they made may be what the
    /// device refused, and the slot's textures leave the device, so the next
    /// frame builds and uploads them again.
    pub(super) fn prepare_frame(
        &mut self,
        slot: SlotId,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        error_scopes: Option<&mut crate::device::error_scopes::FrameScopeCollector>,
    ) -> Result<PreparedFrame> {
        let mut scopes = error_scopes
            .as_ref()
            .map(|_| crate::device::error_scopes::ErrorScopes::push(self.domain.device()));
        let window = self.domain.frame_errors().open();
        let mut caught = FirstPanic::new();
        let prepared = caught.contain(|| {
            let wrote = self.prepare_textures(slot, size);
            let (painter, blit) = self.after_uploads(wrote, |this| {
                // The blitter first: once the painter is out of `self`, a
                // panic here would drop it with the ledger it holds.
                let blit = this.blit.take().unwrap_or_else(|| {
                    let source = this.pipeline_source();
                    SurfaceBlitter::with_domain(std::sync::Arc::clone(&this.domain), source)
                });
                let painter = this.take_painter(format, size);
                (painter, blit)
            });
            PreparedFrame {
                wrote,
                painter,
                blit,
            }
        });
        let Some(prepared) = prepared else {
            drop(scopes);
            window.close_unwound();
            self.after_unwound_fault(slot, &mut caught);
            if self.unwound_with_the_device(&mut caught) {
                return Err(Error::DeviceLost);
            }
            caught.resume();
            unreachable!("BUG: a contained call that did not return holds its panic")
        };
        let Some(captured) = window.close() else {
            if let (Some(collector), Some(scopes)) = (error_scopes, scopes.take()) {
                collector.collect(scopes);
            }
            return Ok(prepared);
        };
        drop(scopes);
        let PreparedFrame {
            wrote,
            mut painter,
            blit,
        } = prepared;
        if wrote {
            let _flushed = caught.contain(|| self.flush_texture_writes());
        }
        self.painter_reports.gather(&mut painter);
        // The windows' retained images stay, counted by the ledger kept here;
        // what the painter's holders held retires with them.
        self.kept_memory = Some(painter.take_surviving_ledger());
        let _dropped = caught.contain(move || drop((painter, blit)));
        let _settled = caught.contain(|| self.after_fault(slot, captured.fault));
        self.resume_refused(caught, captured.fault);
        Err(Error::from(captured))
    }

    /// Lets go of `painter`, whose frame the device refused, as of a painter
    /// whose frame unwound: its caches, atlas and recordings go (ADR-0305
    /// §7). A panic in the drop joins `caught`.
    pub(super) fn reset_faulted_painter(
        &mut self,
        slot: SlotId,
        painter: Box<FramePainter>,
        caught: &mut FirstPanic,
        fault: GpuFault,
    ) {
        let _went = self.drop_torn_painter(painter, caught);
        let _settled = caught.contain(|| self.after_fault(slot, fault));
    }

    /// Resumes the panic `caught` holds from the cleanup of a frame the
    /// device refused with `fault`, if any, with `fault` kept for the
    /// executor (`RasterBackend::take_unwound_fault`): the fault, not the
    /// cleanup's panic, decides the frame's status.
    pub(super) fn resume_refused(&self, caught: FirstPanic, fault: GpuFault) {
        if caught.is_held() {
            self.domain.frame_errors().keep_unwound(fault);
        }
        caught.resume();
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

    /// Whether the frame that unwound with `caught` ran on an application's
    /// device that is lost: wgpu panics where the engine maps a buffer of a
    /// device that is gone, and an application that draws an interface in a
    /// loop of its own has no executor to catch that. The panic is then
    /// logged and the frame answers [`Error::DeviceLost`], one of the scene's
    /// own that fell on the same frame included: the two cannot be told
    /// apart, and the scene, drawn whole on the next device, panics there
    /// again. `caught` keeps a panic on a device that is there.
    pub(super) fn unwound_with_the_device(&self, caught: &mut FirstPanic) -> bool {
        // Asking submits, which may run the application's callbacks.
        if caught.contain(|| self.domain.finds_a_loss()) != Some(true) {
            return false;
        }
        if let Some(caught) = std::mem::take(caught).into_caught() {
            crate::error::log_contained(caught, "a frame panicked on a device that is lost");
        }
        true
    }

    /// Runs once the painter is let go, on every exit of a refused frame:
    /// `slot`'s external textures leave the device, since an upload of
    /// theirs may be what the device refused, and a frame out of memory also
    /// gives back what the ledger's order takes under `Critical` pressure
    /// (`GpuContext::give_back_memory`) and what the device holds for work it
    /// finished (ADR-0464 §1: a shown window holds one retained image with no
    /// spare to drop).
    ///
    /// The device's table of pipelines keeps none the device refused, seen as
    /// it was built. A browser's WebGPU answers after the frame, so there any
    /// fault may name a pipeline: the table is emptied and the slots order
    /// theirs anew (ADR-0513, Failure paths).
    fn after_fault(&mut self, slot: SlotId, fault: GpuFault) {
        if let Some(kept) = self.slots.textures_mut(slot) {
            kept.leave_device();
        }
        // It may hold the pipeline the device refused, where the table keeps
        // none.
        self.blit = None;
        if fault == GpuFault::OutOfMemory {
            self.give_back_memory(MemoryPressureLevel::Critical);
        }
        if self.domain.uses_error_scopes() {
            self.warmup = None;
            self.domain.pipeline_table().forget();
            self.programs.forget_built();
            self.order_again();
        }
    }

    /// Resets the context and `slot`'s retained state after a browser WebGPU
    /// error scope reports `fault` late for an already settled frame
    /// (ADR-0460 §1, §2; ADR-0464 §2): lets the shared painter go,
    /// drops `slot`'s retained image, or keeps a standing one shown and has the next
    /// frame drawn into another (ADR-0554 §5), marks a full repaint owed
    /// in `slot`'s damage tracker, lets `slot`'s external textures leave the
    /// device, and under `OutOfMemory` reclaims as under `Critical` pressure.
    pub(super) fn apply_slot_late_fault(&mut self, slot: SlotId, fault: GpuFault) {
        let mut caught = FirstPanic::new();
        if let Some(painter) = self.painter.take() {
            let _went = self.drop_torn_painter(painter, &mut caught);
        }
        {
            let Self {
                slots,
                painter,
                kept_memory,
                ..
            } = self;
            let ledger = match (painter.as_mut(), kept_memory.as_mut()) {
                (Some(painter), _) => Some(painter.memory_mut()),
                (None, kept) => kept,
            };
            if let Some(record) = slots.get_mut(slot) {
                match &mut record.target {
                    crate::gpu_context::slots::ContextSlot::Window(window) => {
                        window.reset_after_late_fault(ledger);
                    }
                    crate::gpu_context::slots::ContextSlot::Standing(entry) => {
                        entry.reset_after_late_fault(ledger);
                    }
                    crate::gpu_context::slots::ContextSlot::Offscreen(entry) => {
                        entry.reset_after_late_fault();
                    }
                }
            }
        }
        let _settled = caught.contain(|| self.after_fault(slot, fault));
        caught.resume();
    }
}
