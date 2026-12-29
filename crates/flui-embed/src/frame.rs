//! A frame as a value that settles itself, and the link it settles through.

use std::fmt;
use std::sync::Arc;

use flui_foundation::geometry::DeviceSize;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameEpoch, PresentationAddress};
use flui_layer::ScenePublication;
use flui_runtime::sink::{FrameSettlement, SubmitVerdict};
use smallvec::SmallVec;

use crate::wake::LoopWake;

/// How many frames of an interface may be alive at once: one being drawn and one waiting for it.
pub(crate) const FRAMES_ALIVE: usize = 2;

/// What became of the frames of an interface that ended since its last turn, left by whichever
/// thread had them. It holds no more than [`FRAMES_ALIVE`]: a frame that ended frees its place
/// only when a turn takes its settlement from here.
pub(crate) struct FrameLink {
    address: PresentationAddress,
    ended: CrossThreadMutex<SmallVec<[FrameSettlement; FRAMES_ALIVE]>>,
    wake: Arc<LoopWake>,
}

impl FrameLink {
    pub(crate) fn new(address: PresentationAddress, wake: Arc<LoopWake>) -> Self {
        Self {
            address,
            ended: CrossThreadMutex::new(SmallVec::new()),
            wake,
        }
    }

    /// The interface whose frames settle here.
    pub(crate) fn address(&self) -> PresentationAddress {
        self.address
    }

    /// Leaves `settlement` for the next turn and asks for it: when a turn answered that none was
    /// due, this frame had not ended.
    fn settle(&self, settlement: FrameSettlement) {
        self.ended.lock().push(settlement);
        // Outside the lock: the wake is the application's code.
        self.wake.wake();
    }

    /// Whether a frame ended that no turn has heard of.
    pub(crate) fn has_ended(&self) -> bool {
        !self.ended.lock().is_empty()
    }

    /// Takes the frame that ended first of those no turn has heard of.
    pub(crate) fn take_ended(&self) -> Option<FrameSettlement> {
        let mut ended = self.ended.lock();
        (!ended.is_empty()).then(|| ended.remove(0))
    }
}

/// A picture of the interface to draw, from [`Turn::frame`](crate::Turn::frame).
///
/// It is `Send`, so an application may draw on a thread of its own, and there is nothing to give
/// back: a frame dropped undrawn settles itself, and the next turn offers what it held again. The
/// interface wakes the application for it.
///
/// Two may be alive at once. While they are, a turn answers no third.
#[must_use = "a frame dropped undrawn is offered again by the next turn"]
pub struct EmbeddedFrame {
    /// `None` once whoever draws the frame took it.
    publication: Option<ScenePublication>,
    epoch: FrameEpoch,
    size: DeviceSize,
    link: Arc<FrameLink>,
    settled: bool,
}

impl EmbeddedFrame {
    pub(crate) fn new(
        publication: ScenePublication,
        epoch: FrameEpoch,
        size: DeviceSize,
        link: Arc<FrameLink>,
    ) -> Self {
        Self {
            publication: Some(publication),
            epoch,
            size,
            link,
            settled: false,
        }
    }

    /// The size of the picture in device pixels: what the interface had when the frame was made.
    #[must_use]
    pub fn size(&self) -> DeviceSize {
        self.size
    }

    /// The frame's place among those of its interface.
    #[cfg(feature = "wgpu-31")]
    pub(crate) fn epoch(&self) -> FrameEpoch {
        self.epoch
    }

    /// Whether the frame is of the interface `link` belongs to.
    #[cfg(feature = "wgpu-31")]
    pub(crate) fn is_of(&self, link: &Arc<FrameLink>) -> bool {
        Arc::ptr_eq(&self.link, link)
    }

    /// Takes what the frame holds. It is still to be [settled](Self::settle), and settles as
    /// skipped if whoever draws it unwinds.
    #[cfg(any(feature = "wgpu-31", feature = "testing"))]
    pub(crate) fn take_publication(&mut self) -> ScenePublication {
        self.publication
            .take()
            .expect("BUG: a frame is drawn once, by the call that consumes it")
    }

    /// Leaves the settlement of the frame, `verdict` and what `with` adds to it, for the next turn
    /// and wakes nobody: whoever draws the frame does, once it holds no lock.
    #[cfg(any(feature = "wgpu-31", feature = "testing"))]
    pub(crate) fn leave(
        &mut self,
        verdict: SubmitVerdict,
        with: impl FnOnce(FrameSettlement) -> FrameSettlement,
    ) {
        let settlement = with(FrameSettlement::new(self.link.address, self.epoch, verdict));
        self.settled = true;
        self.link.ended.lock().push(settlement);
    }

    /// Settles the frame as drawn, with no painter.
    #[cfg(feature = "testing")]
    pub(crate) fn drawn(mut self) {
        self.leave(SubmitVerdict::Presented, |settlement| settlement);
        self.link.wake.wake();
    }
}

impl fmt::Debug for EmbeddedFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbeddedFrame")
            .field("epoch", &self.epoch)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Drop for EmbeddedFrame {
    fn drop(&mut self) {
        if !self.settled {
            self.link.settle(FrameSettlement::new(
                self.link.address,
                self.epoch,
                SubmitVerdict::Skipped,
            ));
        }
    }
}
