//! Detached numeric preparation delivered after the runtime checkout returns.

use std::rc::{Rc, Weak};

use flui_foundation::{PresentationAddress, TextSizeRequest};
use flui_painting::TextSizingSource;
use flui_platform::FrameRequest;

use super::{Delivery, DispatchError, OwnerCore, OwnerEffects, RuntimeWork};
use crate::ui_runtime::{TextSizingSettlement, TextSizingWork};

/// How often one delivered frame runs again for the text sizes it waits for. Each run asks for the
/// sizes one more round of layout finds (the texts of a lazy child follow those of its parent), so a
/// page ends in two or three. The bound is for a source that says it answered and did not: past it
/// the frame waits for the next refresh.
const RESUMED_RUNS: u8 = 8;

/// The frame of a delivery and how often its text sizes may still run it again.
#[derive(Clone, Copy, Debug)]
pub(super) struct FrameRun {
    pub(super) request: FrameRequest,
    runs_left: u8,
}

impl FrameRun {
    /// The frame the platform asked for.
    pub(super) fn first(request: FrameRequest) -> Self {
        Self {
            request,
            runs_left: RESUMED_RUNS,
        }
    }

    /// Whether this is a run after the first.
    pub(super) fn is_resumed(self) -> bool {
        self.runs_left < RESUMED_RUNS
    }

    /// The same frame once more, for the same vsync, without the reports its first run consumed: an
    /// earlier frame shown, content the platform lost. `None` once its runs are used up.
    fn again(mut self) -> Option<Self> {
        self.runs_left = self.runs_left.checked_sub(1)?;
        self.request.presented = None;
        self.request.content_lost = false;
        Some(self)
    }
}

/// Lets the frontiers one delivery exported run its frame again, for as long as it lives: the
/// delivery drops it once the host has been asked, and a later answer asks for a frame instead.
pub(super) struct AnsweringDelivery {
    address: PresentationAddress,
    frame: Option<FrameRun>,
    open: Rc<()>,
}

impl AnsweringDelivery {
    /// The delivery of `frame` to `address`; `None` is one that ran no frame.
    pub(super) fn new(address: PresentationAddress, frame: Option<FrameRun>) -> Self {
        Self {
            address,
            frame: frame.and_then(FrameRun::again),
            open: Rc::new(()),
        }
    }

    pub(super) fn frontier(
        &self,
        owner: &Rc<OwnerCore>,
        work: TextSizingWork,
    ) -> TextSizingFrontier {
        let address = PresentationAddress {
            ui_runtime_id: self.address.ui_runtime_id,
            presentation_id: work.presentation(),
        };
        TextSizingFrontier {
            owner: Rc::downgrade(owner),
            address,
            work,
            // A sibling's frame has a request of its own.
            held: self
                .frame
                .filter(|_| address == self.address)
                .map(|run| HeldFrame {
                    run,
                    delivery: Rc::downgrade(&self.open),
                }),
        }
    }
}

/// The frame a frontier holds up, and whether its delivery still runs.
struct HeldFrame {
    run: FrameRun,
    delivery: Weak<()>,
}

/// One presentation's owned preparation request, without a runtime borrow.
/// Native captures and numeric admission remain with the application host.
pub struct TextSizingFrontier {
    owner: Weak<OwnerCore>,
    address: PresentationAddress,
    work: TextSizingWork,
    held: Option<HeldFrame>,
}

impl std::fmt::Debug for TextSizingFrontier {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextSizingFrontier")
            .field("address", &self.address)
            .field("source", self.source())
            .field("requests", &self.requests())
            .finish_non_exhaustive()
    }
}

impl TextSizingFrontier {
    /// Exact installed presentation that requested these answers.
    #[must_use]
    pub fn address(&self) -> PresentationAddress {
        self.address
    }

    /// Numeric authority selected by the actual text consumer.
    #[must_use]
    pub fn source(&self) -> &TextSizingSource {
        self.work.source()
    }

    /// Finite unresolved requests from the retained layout attempt.
    #[must_use]
    pub fn requests(&self) -> &[TextSizeRequest] {
        self.work.requests()
    }

    /// Return the preparation result through the same owner FIFO as input.
    /// A ready result requires the host to have admitted the numeric answers.
    ///
    /// Settled ready before [`OwnerEffects::text_sizing`] returns, the answer runs the frame it held
    /// up again in the same delivery, for the same vsync. Settled later, it asks the window for a
    /// frame.
    ///
    /// # Errors
    /// Refuses an expired or closing presentation, withdrawn host or publication.
    pub fn settle(
        self,
        outcome: TextSizingSettlement,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        let resumes = self
            .held
            .filter(|held| {
                matches!(outcome, TextSizingSettlement::Ready) && held.delivery.strong_count() != 0
            })
            .map(|held| held.run);
        core.deliver(
            RuntimeWork::TextSizingSettled(self.address, self.work, outcome, resumes),
            effects,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_after_the_first_keeps_the_vsync_and_not_the_reports() {
        let vsync = flui_platform::EventTime::from_nanos(7);
        let first = FrameRun::first(FrameRequest::from(vsync).content_lost());
        assert!(!first.is_resumed());
        let again = first.again().expect("the first of the runs left");
        assert!(again.is_resumed());
        assert!(!again.request.content_lost);
        assert_eq!(again.request.presented, None);
        assert_eq!(again.request.vsync, first.request.vsync);
        assert_eq!(
            std::iter::successors(Some(again), |run| run.again()).count(),
            usize::from(RESUMED_RUNS)
        );
    }
}
