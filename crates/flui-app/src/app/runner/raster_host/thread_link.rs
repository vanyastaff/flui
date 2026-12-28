//! What is asked of a raster thread without the host, which code of another's
//! may hold: the thread's link to each window's slot, for the wait of a live
//! resize, and the wait for a slot to come down.

use std::rc::Rc;
use std::sync::Arc;

use super::Redraws;

use flui_engine::{RasterSender, executor::SlotId};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, PresentationAddress};
use flui_platform::SurfaceTarget;

/// What a window's detach and a step of its live resize need of a raster
/// thread without the host: the thread, its sender and each window's slot. The
/// host writes it as it places the executor and attaches and detaches slots,
/// with no code of another's running.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct ThreadLink {
    /// Weak: the executor the host retires stops when the host lets go of
    /// it, not when the last window lets go of the link.
    pub(super) thread: Option<(
        std::rc::Weak<flui_engine::ExecutorHandle>,
        RasterSender,
        Redraws,
    )>,
    /// Each window's slot, with the target its surfaces were made over, which a
    /// detach that finds the thread wedged keeps past the window's close.
    pub(super) slots: rustc_hash::FxHashMap<PresentationAddress, (SlotId, Arc<dyn SurfaceTarget>)>,
    /// Each popup's slot, as a window's.
    pub(super) popups: Vec<(PresentationAddress, PopupId, SlotId, Arc<dyn SurfaceTarget>)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ThreadLink {
    /// The wait for the thread to let go of `leaving` of `address`'s window, when a
    /// raster thread holds it.
    pub(super) fn wait_for(
        &self,
        address: PresentationAddress,
        leaving: Leaving,
    ) -> Option<SlotWait> {
        let (handle, sender, redraws) = self.thread.as_ref()?;
        let (slot, target) = self.slots.get(&address)?;
        Some(SlotWait {
            handle: handle.upgrade()?,
            sender: sender.clone(),
            slot: *slot,
            redraws: redraws.clone(),
            target: Arc::clone(target),
            leaving,
        })
    }

    /// The thread that draws `address`'s frames, when it is not the owner's,
    /// with its sender and the window's slot.
    pub(super) fn drawing(
        &self,
        address: PresentationAddress,
    ) -> Option<(Rc<flui_engine::ExecutorHandle>, RasterSender, SlotId)> {
        let (handle, sender, _) = self.thread.as_ref()?;
        let (slot, _) = self.slots.get(&address)?;
        Some((handle.upgrade()?, sender.clone(), *slot))
    }
}

/// What a raster thread is to let go of.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaving {
    /// The window's slot, which closes.
    Slot,
    /// The window's surface, which the platform takes back; the slot stays for another.
    Surface,
}

/// What a raster thread has to let go of before the window's surface is
/// given back.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct SlotWait {
    pub(super) leaving: Leaving,
    pub(super) handle: Rc<flui_engine::ExecutorHandle>,
    pub(super) sender: RasterSender,
    pub(super) slot: SlotId,
    /// The windows a death this wait finds wakes, each to settle what the
    /// executor will not and to report it dead.
    pub(super) redraws: Redraws,
    /// What the window's surfaces were made over: a thread that does not
    /// answer may still present over it.
    pub(super) target: Arc<dyn SurfaceTarget>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SlotWait {
    /// Wait until the thread took the slot down, or let go of its surface, as long as it
    /// gets something done every [`flui_engine::executor::WEDGED_AFTER`]; answers whether it
    /// did. A thread that does not dies: the window's native window is kept past its
    /// close and the target is leaked, and every window still attached is
    /// asked for a frame, whose wake quarantines it (ADR-0305 §9). A panic of
    /// the host's keep, the log's subscriber or a window's redraw requester
    /// is held in `caught`, and the target is leaked after any of them.
    pub(super) fn wait(self, caught: &mut FirstPanic) -> bool {
        let bound = flui_engine::executor::WEDGED_AFTER;
        let let_go = match self.leaving {
            Leaving::Slot => self.handle.detach(&self.sender, self.slot, bound),
            Leaving::Surface => self.handle.release(&self.sender, self.slot, bound),
        };
        match let_go {
            Ok(()) => true,
            Err(failure) => {
                // First, before any code that is not the host's: the native
                // window the wedged thread may still present to outlives
                // the close.
                let _kept = caught.contain(|| self.target.keep_past_close());
                let _logged = caught.contain(|| {
                    tracing::error!(%failure, leaving = ?self.leaving, "raster host: the raster thread did not let go of a window");
                });
                let _woken = caught.contain(|| self.redraws.wake());
                // The target lives until the process exits, so the handles
                // the wedged thread holds stay the host's (ADR-0305 §9).
                #[expect(
                    clippy::mem_forget,
                    reason = "ADR-0305 §9: a raster thread that did not answer may still present over this target"
                )]
                std::mem::forget(self.target);
                false
            }
        }
    }
}
