//! A tree held to its recomputation (ADR-0406 §3): [`Tester::recompute`] settles, captures the
//! frame, reassembles the window through the command a hot reload sends, settles, captures the
//! frame computed whole, and compares the two seam by seam. A retained result the reassemble
//! discards and the incremental path kept past its input parts the two captures at the seam that
//! kept it.
//!
//! The verb exists only on `Tester<Headless<_>>`: a device's connection has no frame to compute
//! whole, so a scenario over another [`Target`] that calls it does not compile (`scenario_ui`'s
//! `recompute_on_a_connection`).

use std::num::NonZeroU64;
use std::panic::Location;

use super::{Divergences, FrameCapture, Seam};
use crate::scenario::{Headless, Target, TestError, Tester};

/// What a [`Tester::recompute`] that held compared.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Recomputation {
    /// The seams both captures held and the comparison found equal.
    pub held: Vec<Seam>,
    /// The frames the reassemble presented; never zero.
    pub frames: NonZeroU64,
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// Settles, captures the frame, reassembles the window (ADR-0393 §1), settles, captures
    /// again, and panics where the two captures part: a retained result that outlived its
    /// input, or a mark the incremental path did not make.
    ///
    /// It ends any [`Settled`](crate::scenario::Settled) the test held, and the window holds a
    /// frame computed whole after it, whether the comparison held or parted.
    #[track_caller]
    pub fn recompute(&mut self) -> Recomputation {
        match self.try_recompute() {
            Ok(recomputation) => recomputation,
            Err(error) => error.raise(),
        }
    }

    /// [`Self::recompute`], answering what it found.
    ///
    /// # Errors
    ///
    /// [`TestError::Stale`] with the seams the two captures part at,
    /// [`TestError::NotRecomputed`] when the window would present no frame for the reassemble
    /// (it is hidden) or its UI runtime refused the request (its command inbox is full), and the
    /// errors of [`try_settle`](Self::try_settle), which answer a closed window.
    #[track_caller]
    pub fn try_recompute(&mut self) -> Result<Recomputation, TestError> {
        let caller = Location::caller();
        let (step, _running) = self.begin("recompute", caller);
        drop(self.try_settle()?);
        let settled = self.frame().capture();
        // A window that would present nothing is refused before the reassemble is sent: one
        // applied unseen would make the frame the window presents once shown a frame computed
        // whole, which the next recomputation would take for the settled one.
        let reassembled = self.connection_mut().host_mut().is_ok_and(|host| {
            host.primary_presents()
                && host.try_ui_runtime().is_some_and(|ui_runtime| {
                    ui_runtime.command_sender().request_reassemble().is_ok()
                })
        });
        if !reassembled {
            return Err(self.not_recomputed(&step));
        }
        drop(self.try_settle()?);
        let recomputed = self.frame().capture();
        // The frame the reassemble computes is presented in the turn that applies it: a mode the
        // rebuilt tree asks of its window reaches the UI runtime at the next turn, after it.
        let frames = NonZeroU64::new(
            recomputed
                .taken_on()
                .frame
                .saturating_sub(settled.taken_on().frame),
        )
        .expect("BUG: a shown window presents the frame its reassemble schedules");
        // A scenario's window keeps the size and scale it was built to (ADR-0400 §1): the
        // headless window refuses a resize and keeps a frame or a mode it takes as chrome.
        let parted = settled
            .divergence(&recomputed)
            .expect("BUG: a scenario's window keeps the size and scale it was built to");
        if !parted.blamed.is_empty() {
            return Err(TestError::Stale {
                divergences: Box::new(parted),
                diagnosis: Box::new(self.diagnosis(&step, Vec::new(), Vec::new())),
            });
        }
        Ok(Recomputation {
            held: held(&settled, &recomputed, &parted),
            frames,
        })
    }

    fn not_recomputed(&mut self, step: &crate::scenario::Step) -> TestError {
        TestError::NotRecomputed {
            diagnosis: Box::new(self.diagnosis(step, Vec::new(), Vec::new())),
        }
    }
}

/// The seams both captures hold, which `parted` found equal.
fn held(settled: &FrameCapture, recomputed: &FrameCapture, parted: &Divergences) -> Vec<Seam> {
    settled
        .seams()
        .iter()
        .copied()
        .filter(|seam| recomputed.record(*seam).is_some() && !parted.absent.contains(seam))
        .collect::<Vec<Seam>>()
}
