//! What the browser runner owes a lost GPU, kept apart from the browser.
//!
//! A canvas loses its graphics in two ways. A WebGL context is taken away
//! (`webglcontextlost`) and may be given back (`webglcontextrestored`); a
//! WebGPU device is lost for good (`GPUDevice.lost`) and a new one can be asked
//! for at once. Either way the renderer has to be rebuilt, and the frame that
//! would have noticed the loss may never come: a hidden tab has no animation
//! frames. The ledger records what happened, so the wake that the loss raises
//! can start the rebuild without waiting for a frame, and so a rebuild is never
//! started against a context that has not come back.
//!
//! It holds no browser type, so its rules run under the native test runner.
//! Everything that reaches it runs on the page's one thread (ADR-0323 §1): the
//! canvas's surface route, the frame driver, and the rebuild future the page's
//! local executor polls.

use std::cell::Cell;
use std::rc::Rc;

/// The graphics losses seen since the renderer was last rebuilt.
#[derive(Default)]
pub(super) struct GpuLossLedger {
    state: Cell<State>,
}

#[derive(Clone, Copy, Default)]
struct State {
    /// Something was lost and no rebuild has taken it on.
    rebuild_owed: bool,
    /// The WebGL context is gone and has not been restored: any rebuild now
    /// would be made against nothing, and no frame can draw.
    context_lost: bool,
    /// A rebuild is running; a second one would race it for the renderer.
    rebuilding: bool,
    /// The browser gave a device once, so the system has a GPU FLUI draws on.
    had_device: bool,
    /// A rebuild finished: the canvas starts empty, so the presentation must
    /// paint everything again.
    repaint_owed: bool,
}

impl GpuLossLedger {
    /// Change the state with `change` and return what it answers. `change`
    /// works on a copy and never reaches the cell, so no write is lost.
    fn update<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.state.get();
        let answer = change(&mut state);
        self.state.set(state);
        answer
    }

    /// The WebGL context was lost. Frames stop and no rebuild starts until
    /// [`record_context_restore`](Self::record_context_restore).
    pub(super) fn record_context_loss(&self) {
        self.update(|state| {
            state.context_lost = true;
            state.rebuild_owed = true;
        });
    }

    /// The WebGL context came back: what was built on the lost one is dead,
    /// so a rebuild is owed now that it can succeed.
    pub(super) fn record_context_restore(&self) {
        self.update(|state| {
            state.context_lost = false;
            state.rebuild_owed = true;
        });
    }

    /// The graphics device is lost (`GPUDevice.lost`, which the GPU context
    /// reports to the raster host).
    /// A new one can be asked for at once, though a browser may have none to give yet.
    pub(super) fn record_device_loss(&self) {
        self.update(|state| state.rebuild_owed = true);
    }

    /// Whether a frame may draw: not while the WebGL context is lost.
    pub(super) fn can_draw(&self) -> bool {
        !self.state.get().context_lost
    }

    /// Claim the rebuild, when one is owed, can succeed and none is running.
    ///
    /// A loss that arrives while the claim is held owes another rebuild: the
    /// claim clears the debt, the loss sets it again.
    #[must_use]
    pub(super) fn claim_rebuild(self: &Rc<Self>) -> Option<RebuildClaim> {
        let claimed = self.update(|state| {
            if !state.rebuild_owed || state.context_lost || state.rebuilding {
                return false;
            }
            state.rebuild_owed = false;
            state.rebuilding = true;
            true
        });
        claimed.then(|| RebuildClaim {
            ledger: Rc::clone(self),
            end: End::Owed,
        })
    }

    /// Claim the first build of the renderer, which no loss owes: the
    /// ledger holds it like a rebuild, so a loss that arrives while the
    /// adapter is being asked for does not start a second one beside it.
    /// Dropped unfinished, it owes the build again.
    #[must_use]
    pub(super) fn claim_initialization(self: &Rc<Self>) -> RebuildClaim {
        self.update(|state| state.rebuilding = true);
        RebuildClaim {
            ledger: Rc::clone(self),
            end: End::Owed,
        }
    }

    /// Whether the presentation owes a full repaint after a rebuild; reading
    /// it clears it.
    #[must_use]
    pub(super) fn take_repaint_owed(&self) -> bool {
        self.update(|state| std::mem::take(&mut state.repaint_owed))
    }
}

/// The right to rebuild the renderer, held until the rebuild ends.
///
/// Dropping it without [`complete`](Self::complete) or a final
/// [`no_device`](Self::no_device): the rebuild failed, was
/// abandoned, or its future was dropped unfinished. That owes the rebuild again,
/// to the next wake rather than at once: a driver still resetting would be
/// asked in a tight loop, and the browser's animation frames pace a visible
/// tab.
pub(super) struct RebuildClaim {
    ledger: Rc<GpuLossLedger>,
    end: End,
}

/// What a claim leaves behind.
#[derive(Clone, Copy)]
enum End {
    /// The build is owed again.
    Owed,
    /// The page draws again.
    Built,
    /// The system has no GPU for the page: nothing is owed.
    Unsupported,
}

impl RebuildClaim {
    /// The rebuild produced a renderer: the presentation repaints.
    pub(super) fn complete(mut self) {
        self.end = End::Built;
    }

    /// The browser gave a device, whatever becomes of the build it is for.
    pub(super) fn device_given(&self) {
        self.ledger.update(|state| state.had_device = true);
    }

    /// No backend gave a device. Answers whether the system is below what FLUI
    /// draws on, so asking again finds the same.
    ///
    /// A page that had a device once is not on such a system: a browser whose GPU
    /// process has just died answers with no adapter until the next one runs, and the
    /// build stays owed.
    pub(super) fn no_device(mut self) -> bool {
        let unsupported = !self.ledger.state.get().had_device;
        if unsupported {
            self.end = End::Unsupported;
        }
        unsupported
    }
}

impl Drop for RebuildClaim {
    fn drop(&mut self) {
        let end = self.end;
        self.ledger.update(|state| {
            state.rebuilding = false;
            match end {
                End::Owed => state.rebuild_owed = true,
                End::Built => {
                    state.repaint_owed = true;
                }
                End::Unsupported => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::GpuLossLedger;

    fn ledger() -> Rc<GpuLossLedger> {
        Rc::default()
    }

    #[test]
    fn a_device_loss_is_rebuilt_at_once() {
        let loss = ledger();
        assert!(
            loss.claim_rebuild().is_none(),
            "nothing is owed before a loss"
        );
        loss.record_device_loss();
        assert!(loss.can_draw(), "a lost device has no context to wait for");
        let claim = loss.claim_rebuild().expect("owed");
        assert!(loss.claim_rebuild().is_none(), "one rebuild at a time");
        claim.complete();
        assert!(
            loss.claim_rebuild().is_none(),
            "a finished rebuild owes nothing"
        );
    }

    #[test]
    fn a_lost_context_waits_for_its_restoration() {
        let loss = ledger();
        loss.record_context_loss();
        assert!(!loss.can_draw());
        assert!(
            loss.claim_rebuild().is_none(),
            "a rebuild now would be made on nothing"
        );
        loss.record_context_restore();
        assert!(loss.can_draw());
        assert!(
            loss.claim_rebuild().is_some(),
            "the restored context is rebuilt on"
        );
    }

    #[test]
    fn a_restoration_without_a_loss_still_rebuilds() {
        let loss = ledger();
        loss.record_context_restore();
        assert!(
            loss.claim_rebuild().is_some(),
            "what was built on the context is dead"
        );
    }

    #[test]
    fn a_loss_during_a_rebuild_owes_another() {
        let loss = ledger();
        loss.record_device_loss();
        let claim = loss.claim_rebuild().expect("owed");
        loss.record_device_loss();
        assert!(
            loss.claim_rebuild().is_none(),
            "the running rebuild is not doubled"
        );
        claim.complete();
        assert!(
            loss.claim_rebuild().is_some(),
            "the loss during it is still owed"
        );
    }

    #[test]
    fn a_claim_that_is_dropped_owes_the_rebuild_again() {
        let loss = ledger();
        loss.record_device_loss();
        drop(loss.claim_rebuild().expect("owed"));
        assert!(!loss.take_repaint_owed(), "nothing was drawn to repaint");
        assert!(
            loss.claim_rebuild().is_some(),
            "a failed or abandoned rebuild is owed again"
        );
    }

    #[test]
    fn a_loss_during_the_first_build_waits_for_it() {
        let loss = ledger();
        let first = loss.claim_initialization();
        loss.record_device_loss();
        assert!(
            loss.claim_rebuild().is_none(),
            "no second build beside the first"
        );
        first.complete();
        assert!(
            loss.claim_rebuild().is_some(),
            "the loss during it is still owed"
        );
    }

    #[test]
    fn a_first_build_that_fails_is_owed_again() {
        let loss = ledger();
        drop(loss.claim_initialization());
        assert!(loss.claim_rebuild().is_some(), "the next wake builds again");
    }

    #[test]
    fn no_device_is_final_only_before_the_first_context() {
        let loss = ledger();
        assert!(
            loss.claim_initialization().no_device(),
            "the system has no GPU for the page"
        );
        assert!(
            loss.claim_rebuild().is_none(),
            "asking again finds the same"
        );
        assert!(!loss.take_repaint_owed(), "nothing was built");

        let loss = ledger();
        let first = loss.claim_initialization();
        first.device_given();
        // Its canvas took no slot: the device is known all the same.
        drop(first);
        loss.record_device_loss();
        for _ in 0..3 {
            let claim = loss
                .claim_rebuild()
                .expect("the browser has no GPU process yet");
            assert!(!claim.no_device());
        }
        loss.claim_rebuild().expect("still owed").complete();
        assert!(loss.claim_rebuild().is_none(), "drawn again");
    }

    #[test]
    fn a_rebuild_owes_one_repaint() {
        let loss = ledger();
        assert!(!loss.take_repaint_owed());
        loss.record_device_loss();
        let claim = loss.claim_rebuild().expect("owed");
        assert!(!loss.take_repaint_owed(), "not before it finishes");
        claim.complete();
        assert!(loss.take_repaint_owed());
        assert!(!loss.take_repaint_owed(), "read once");
    }

    #[test]
    fn a_context_lost_while_rebuilding_waits_for_the_restoration() {
        let loss = ledger();
        loss.record_device_loss();
        let claim = loss.claim_rebuild().expect("owed");
        loss.record_context_loss();
        claim.complete();
        assert!(!loss.can_draw());
        assert!(loss.claim_rebuild().is_none());
        loss.record_context_restore();
        assert!(loss.claim_rebuild().is_some());
    }
}
