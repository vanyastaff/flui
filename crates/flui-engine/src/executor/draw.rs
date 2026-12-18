//! One draw the executor asks of its backend, and what came of it: a slot's frame, a tick of its
//! tracked scene, or a scene lent to `render_immediate`.
//!
//! Every draw runs contained, and leaves its slot in the same state whatever asked for it: a
//! draw that was not shown owes the slot a full repaint, since the screen no longer shows what
//! the slot last drew, and a draw that unwound dropped the painter every slot shares
//! (ADR-0305 §7). What the draw's outcome then means (a frame's settlement, the end of the
//! ticks, a lent scene's answer) is the caller's.

use std::any::Any;

use flui_foundation::panic::FirstPanic;

use super::{
    ExecutorSlot, FrameStatus, PresentOutcome, RESET, RasterBackend, RasterCounters, SlotId,
    SurfaceLoss, shared::SharedState,
};
use crate::error::{Error, Recoverability};

/// What a draw the backend was asked for came to.
#[expect(
    clippy::large_enum_variant,
    reason = "one answer lives on the stack per draw; boxing the counters would allocate on every frame (ADR-0328)"
)]
pub(super) enum Drawn {
    /// On the screen (`presented`), or drawn with no damage to show.
    Shown {
        presented: bool,
        /// The draw's raster counters, when the call read them.
        counters: Option<RasterCounters>,
    },
    /// The backend drew nothing: the slot is shown, and its surface had no image to draw into
    /// (an occluded window).
    NotShown,
    /// The backend refused: the error, the verdict a frame settles with, and what the refusal
    /// did to the slot's surface, which the caller commits.
    Refused {
        error: Error,
        verdict: FrameStatus,
        loss: SurfaceLoss,
    },
    /// The draw unwound in the painter, which every slot shares and is dropped; the payload is
    /// the caller's to hold or resume.
    Panicked(Box<dyn Any + Send>),
}

impl Drawn {
    /// Whether the draw reached the painter, whose transient pools it then filled: true for a
    /// shown draw, one that panicked and one refused with its surface kept, and false for a
    /// draw the surface turned away before anything was painted (not shown, lost or dropped).
    /// The idle release counts from the last draw that painted.
    pub(super) fn painted(&self) -> bool {
        match self {
            Self::Shown { .. } | Self::Panicked(_) => true,
            Self::Refused { loss, .. } => *loss == SurfaceLoss::Kept,
            Self::NotShown => false,
        }
    }
}

/// Ask `backend` for a draw of `slot` through `call`, contained, and say what came of it.
///
/// `call` makes the backend call and answers its outcome with the raster counters it read, if
/// any; a counter read panics into the draw's panic. Every outcome but a shown one owes the slot
/// a full repaint, and a panic is counted as a painter reset in `shared` before this returns, so
/// an owner that reads a settlement written after it reads the reset too.
pub(super) fn draw<B: RasterBackend>(
    backend: &mut B,
    slot: &mut ExecutorSlot,
    shared: &SharedState,
    call: impl FnOnce(&mut B, SlotId) -> Result<(PresentOutcome, Option<RasterCounters>), Error>,
) -> Drawn {
    let id = slot.id;
    let mut caught = FirstPanic::new();
    let drawn = match caught.contain(|| call(backend, id)) {
        Some(Ok((PresentOutcome::Presented, counters))) => Drawn::Shown {
            presented: true,
            counters,
        },
        Some(Ok((PresentOutcome::NoDamage, counters))) => Drawn::Shown {
            presented: false,
            counters,
        },
        Some(Ok((PresentOutcome::NotShown, _))) => Drawn::NotShown,
        Some(Err(error)) => {
            let (verdict, loss) = classify(&error);
            Drawn::Refused {
                error,
                verdict,
                loss,
            }
        }
        None => {
            shared.note_painter_reset();
            Drawn::Panicked(
                caught
                    .into_payload()
                    .expect("BUG: a contained call that did not return holds its panic"),
            )
        }
    };
    if !matches!(drawn, Drawn::Shown { .. }) {
        slot.owe_full(RESET);
    }
    drawn
}

/// A draw error's verdict, and what it did to the surface.
fn classify(error: &Error) -> (FrameStatus, SurfaceLoss) {
    match error {
        Error::SurfaceReplacementNeeded => (FrameStatus::NotShown, SurfaceLoss::Dropped),
        Error::DeviceLost | Error::GpuUnavailable | Error::GpuProgress { .. } => {
            (FrameStatus::DeviceLost, SurfaceLoss::Kept)
        }
        Error::SurfaceLost | Error::SurfaceValidation => {
            (FrameStatus::SurfaceStale, SurfaceLoss::Lost)
        }
        other if other.recoverability() == Recoverability::Recoverable => {
            (FrameStatus::Retry, SurfaceLoss::Kept)
        }
        _ => (FrameStatus::Failed, SurfaceLoss::Kept),
    }
}
