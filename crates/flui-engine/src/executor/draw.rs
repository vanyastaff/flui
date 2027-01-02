//! One draw the executor asks of its backend, and what came of it: a slot's frame, a tick of its
//! tracked scene, or a scene lent to `render_immediate`.
//!
//! Every draw runs contained, and leaves its slot in the same state whatever asked for it: a
//! draw that was not shown owes the slot a full repaint, since the screen no longer shows what
//! the slot last drew, and a draw that unwound, or whose work the device refused, dropped the
//! painter every slot shares (ADR-0305 §7, ADR-0460 §2). An error's status comes from
//! [`status_of`], and a GPU fault that repeats is raised by the
//! slot's [`FaultStreak`](super::verdict::FaultStreak): its third loses the device while the context's
//! [`FaultRebuilds`] allow another rebuild, and fails its frame once they do not. What the
//! draw's outcome then means (a frame's settlement, the end of the ticks, a lent scene's answer)
//! is the caller's.

use flui_foundation::{
    GpuFault,
    panic::{CaughtPanic, FirstPanic},
};

use super::{
    ExecutorSlot, FrameStatus, PresentOutcome, RESET, RasterBackend, RasterCounters, RedrawOwed,
    SlotFailure, SlotId, SurfaceLoss,
    shared::SharedState,
    verdict::{Escalation, FaultRebuilds, fault_of, status_of},
};
use crate::error::Error;

/// What every draw of a context reads or moves beside its slot: the record its
/// owner reads, where a painter reset is counted, and the rebuilds its faults
/// asked for.
pub(super) struct DrawState<'a> {
    pub(super) shared: &'a SharedState,
    pub(super) rebuilds: &'a mut FaultRebuilds,
}

/// What a draw the backend was asked for came to.
#[expect(
    clippy::large_enum_variant,
    reason = "one answer lives on the stack per draw; boxing the counters would allocate on every frame (ADR-0328)"
)]
pub(super) enum DrawResult {
    /// Drawn: `outcome` is [`PresentOutcome::Presented`] for a draw on the screen, or
    /// [`PresentOutcome::NoDamage`] for one with no damage to show, as the backend answered it.
    Shown {
        outcome: PresentOutcome,
        /// The draw's raster counters, when the call read them.
        counters: Option<RasterCounters>,
        /// What a presented draw left out that the slot's next one may draw
        /// ([`RasterBackend::owes_redraw`]).
        owes_redraw: Option<RedrawOwed>,
    },
    /// The slot is shown and nobody saw a frame of it: its surface had no image to draw into (an
    /// occluded window), the window refused the layer the frame was presented on (ADR-0500 §4), or
    /// the executor died before the draw was asked for (ADR-0305 §9).
    NotShown,
    /// The backend refused: the error, the verdict a frame settles with, and what the refusal
    /// did to the slot's surface, which the caller commits.
    Refused {
        error: Error,
        verdict: FrameStatus,
        loss: SurfaceLoss,
    },
    /// The draw unwound in the painter, which every slot shares and is dropped; the payload is
    /// the caller's to hold or resume. A GPU fault the frame raised before it unwound decides
    /// its `verdict`; without one it is a retry.
    Panicked {
        payload: CaughtPanic,
        verdict: FrameStatus,
        fault: Option<GpuFault>,
    },
}

impl DrawResult {
    /// Whether the draw reached the painter, whose transient pools it then filled: true for a
    /// shown draw, one that panicked and one refused with its surface kept, and false for a
    /// draw the surface turned away (not shown, lost or dropped), nearly always before anything
    /// was painted: a frame on a layer the window refuses is owed again, and the draw of that one
    /// counts. The idle release counts from the last draw that painted.
    pub(super) fn painted(&self) -> bool {
        match self {
            Self::Shown { .. } | Self::Panicked { .. } => true,
            Self::Refused { loss, .. } => *loss == SurfaceLoss::Kept,
            Self::NotShown => false,
        }
    }

    /// The GPU fault the draw's frame raised, which its settlement carries.
    pub(super) fn fault(&self) -> Option<GpuFault> {
        match self {
            Self::Refused { error, .. } => fault_of(error),
            Self::Panicked { fault, .. } => *fault,
            Self::Shown { .. } | Self::NotShown => None,
        }
    }
}

/// Ask `backend` for a draw of `slot` through `call`, contained, and say what came of it.
///
/// `call` makes the backend call and answers its outcome with the raster counters it read, if
/// any; a counter read panics into the draw's panic. Every outcome but a shown one owes the slot
/// a full repaint. A panic, or a GPU fault, is counted as a painter reset in `state.shared`
/// before this returns, so an owner that reads a settlement written after it reads the reset
/// too. A status of [`FrameStatus::DeviceLost`] marks the backend's device lost here, whatever
/// error gave it, so the executor's next look at the device starts its rebuild. A fault past
/// the rebuilds the context allows ([`FaultRebuilds`]) fails its frame and holds
/// [`Error::GpuFaultPersists`] as the slot's failure, once.
///
/// The panic of a display list or an effect layer the draw left out and answered all the same is
/// held for the owner beside whatever the draw came to, and is no painter reset for it: what
/// every window shows stands, and its next frame draws its damage alone (ADR-0540 §5).
///
/// The backend calls made after `call` (what a shown draw left out, the fault an unwound
/// frame left, the loss of the device) run contained too; the first of their panics is answered
/// beside the draw for the caller to hold as the slot's, after the draw's own.
///
/// None of these calls is made once the executor died, `call` included: a draw that was not asked
/// for was not shown (ADR-0305 §9).
pub(super) fn draw<B: RasterBackend>(
    backend: &mut B,
    slot: &mut ExecutorSlot,
    state: DrawState<'_>,
    call: impl FnOnce(&mut B, SlotId) -> Result<(PresentOutcome, Option<RasterCounters>), Error>,
) -> (DrawResult, Option<CaughtPanic>) {
    let DrawState { shared, rebuilds } = state;
    let id = slot.id;
    let mut caught = FirstPanic::new();
    let mut after = FirstPanic::new();
    let draw_result = match shared.ask_backend(&mut caught, || call(backend, id)) {
        Some(Ok((outcome @ (PresentOutcome::Presented | PresentOutcome::NoDamage), counters))) => {
            let owes_redraw = if outcome == PresentOutcome::Presented {
                shared
                    .ask_backend(&mut after, || backend.owes_redraw(id))
                    .flatten()
            } else {
                None
            };
            DrawResult::Shown {
                outcome,
                counters,
                owes_redraw,
            }
        }
        Some(Ok((PresentOutcome::NotShown, _))) => DrawResult::NotShown,
        Some(Err(error)) => {
            let (status, loss) = status_of(&error);
            let verdict = match fault_of(&error) {
                Some(fault) => {
                    shared.note_painter_reset();
                    escalate(slot, rebuilds, fault)
                }
                None => status,
            };
            DrawResult::Refused {
                error,
                verdict,
                loss,
            }
        }
        None => match caught.into_caught() {
            // The executor died before the call.
            None => DrawResult::NotShown,
            Some(payload) => {
                shared.note_painter_reset();
                let fault = shared
                    .ask_backend(&mut after, || backend.take_unwound_fault())
                    .flatten();
                let verdict = match fault {
                    Some(fault) => escalate(slot, rebuilds, fault),
                    None => FrameStatus::Retry,
                };
                DrawResult::Panicked {
                    payload,
                    verdict,
                    fault,
                }
            }
        },
    };
    let verdict = match &draw_result {
        DrawResult::Shown {
            outcome: PresentOutcome::Presented,
            ..
        } => {
            // While asynchronous error scopes are in flight (browser WebGPU,
            // ADR-0460 §1), an optimistic present has not cleared validation on
            // the GPU yet: `ScopeEvent::CleanPresented` resets the streak once
            // all scopes of the draw resolve `None`.
            let pending_scopes = shared
                .ask_backend(&mut after, || backend.has_pending_frame_errors(id))
                .unwrap_or(false);
            if !pending_scopes {
                slot.faults.reset();
                rebuilds.presented();
            }
            None
        }
        DrawResult::Refused { verdict, .. } | DrawResult::Panicked { verdict, .. } => {
            Some(*verdict)
        }
        DrawResult::Shown { .. } | DrawResult::NotShown => None,
    };
    if verdict == Some(FrameStatus::DeviceLost) {
        shared.ask_backend(&mut after, || backend.lose_device());
    }
    if let Some(caught) = shared
        .ask_backend(&mut after, || backend.take_left_out_panic(id))
        .flatten()
    {
        // Dropped with the inbox unlocked: its payload's destructor is user code.
        let extra = slot.inbox.lock().left_out.hold(caught);
        drop(extra);
    }
    if !matches!(draw_result, DrawResult::Shown { .. }) {
        slot.owe_full(RESET);
    }
    (draw_result, after.into_caught())
}

/// The status of a draw of `slot` the device refused with `fault`, one more in
/// the slot's run; the first draw past the context's rebuilds holds why its
/// frames now fail.
pub(super) fn escalate(
    slot: &mut ExecutorSlot,
    rebuilds: &mut FaultRebuilds,
    fault: GpuFault,
) -> FrameStatus {
    match slot.faults.escalate(rebuilds) {
        Escalation::Settles(status) => status,
        Escalation::Persists => {
            // A refusal never displaces a held failure, so what comes back is this one.
            let _not_held =
                slot.inbox
                    .lock()
                    .hold_failure(SlotFailure::Refused(Error::GpuFaultPersists {
                        fault,
                        rebuilds: rebuilds.allowed(),
                    }));
            FrameStatus::Failed
        }
    }
}
