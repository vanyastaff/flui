//! A frame as a value that settles itself, and the link it settles through.

use std::fmt;
use std::sync::Arc;

use flui_foundation::FrameEpoch;
use flui_foundation::geometry::DeviceSize;
use flui_foundation::sync::CrossThreadMutex;
use flui_layer::ScenePublication;
use flui_runtime::sink::SubmitVerdict;
use smallvec::SmallVec;

use crate::wake::LoopWake;

/// How many frames of an interface may be alive at once: one being drawn and one waiting for it.
pub(crate) const FRAMES_ALIVE: usize = 2;

/// What became of the frames of an interface that ended since its last turn, left by whichever
/// thread had them. It holds no more than [`FRAMES_ALIVE`]: a frame that ended frees its place
/// only when a turn takes its verdict from here.
pub(crate) struct FrameLink {
    ended: CrossThreadMutex<SmallVec<[(FrameEpoch, SubmitVerdict); FRAMES_ALIVE]>>,
    wake: Arc<LoopWake>,
}

impl FrameLink {
    pub(crate) fn new(wake: Arc<LoopWake>) -> Self {
        Self {
            ended: CrossThreadMutex::new(SmallVec::new()),
            wake,
        }
    }

    /// Leaves `verdict` for the next turn and asks for it: when a turn answered that none was due,
    /// this frame had not ended.
    fn settle(&self, epoch: FrameEpoch, verdict: SubmitVerdict) {
        self.ended.lock().push((epoch, verdict));
        // Outside the lock: the wake is the application's code.
        self.wake.wake();
    }

    /// Whether a frame ended that no turn has heard of.
    pub(crate) fn has_ended(&self) -> bool {
        !self.ended.lock().is_empty()
    }

    /// Takes the frame that ended first of those no turn has heard of.
    pub(crate) fn take_ended(&self) -> Option<(FrameEpoch, SubmitVerdict)> {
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
    /// `None` once the frame has settled.
    publication: Option<ScenePublication>,
    epoch: FrameEpoch,
    size: DeviceSize,
    link: Arc<FrameLink>,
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
        }
    }

    /// The size of the picture in device pixels: what the interface had when the frame was made.
    #[must_use]
    pub fn size(&self) -> DeviceSize {
        self.size
    }

    /// Settles the frame as drawn, and gives what it held.
    #[cfg(feature = "testing")]
    pub(crate) fn settle_drawn(mut self) -> ScenePublication {
        let publication = self
            .publication
            .take()
            .expect("BUG: only settling takes the publication, and it consumes the frame");
        self.link.settle(self.epoch, SubmitVerdict::Presented);
        publication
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
        if self.publication.take().is_some() {
            self.link.settle(self.epoch, SubmitVerdict::Skipped);
        }
    }
}
