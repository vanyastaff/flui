//! What only a [`Tester`] of the in-process [`Headless`] connection has (ADR-0400 §4): a mount
//! with no agent, a measured window over the tester's own steps, and a [`Gesture`] played as it
//! was built, on either depth. The reads of its frame are [`crate::frame`]'s.
//!
//! [`Gesture`]: super::gesture::Gesture

use std::panic::Location;

use flui_protocol::input::ActionSequence;
use flui_view::IntoView;

use super::error::{OrRaise as _, TestError};
use super::headless::{Headless, Unobserved};
use super::target::Target;
use super::target::sealed::Ends;
use super::tester::Tester;
use super::window::TestWindow;
use crate::perf::{Cost, measure};

impl Tester<Headless<Unobserved>> {
    /// Mount `view` in `window` with no agent attached (ADR-0400 §1): the state a cost scenario
    /// measures, where the agent's journal and its work after each frame are not part of the
    /// counts. Its first frame is presented.
    ///
    /// The tester pumps, reads its frame through [`Tester::frame`], measures through
    /// [`Tester::measure`] and plays a gesture as it was built through [`Tester::perform`], as
    /// host input on its clock; it finds, aims and expects nothing, since nothing resolves a
    /// locator. Its end settles, unmounts, releases and reads the [ledger](Self::ledger) and what
    /// is left behind; it audits nothing, as no agent reads the window's semantics.
    ///
    /// # Panics
    ///
    /// When a registration of `window` conflicts with another, or the first frame fails.
    #[track_caller]
    #[must_use]
    pub fn mount_unobserved(view: impl IntoView, window: TestWindow) -> Self {
        let connection = Headless::mount_unobserved(view, &window);
        let id = connection.window_id();
        Self::over(connection, id)
    }
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// Run `steps` in a perf window and return what they cost ([`crate::perf::measure`],
    /// ADR-0396 §1): what they asked of the heap on this thread, and the window a hold that
    /// counts instructions runs again under callgrind. What their frames did, phase by phase, is
    /// the [frame's report](crate::frame::Frame::report) after the last pump in them.
    ///
    /// The counterpart in Flutter 3.50.1 is `traceAction`, whose timeline a benchmark reads in
    /// time; FLUI counts, so a baseline is held exactly.
    pub fn measure(&mut self, steps: impl FnOnce(&mut Self)) -> Cost {
        let ((), cost) = measure(|| steps(self));
        cost
    }

    /// Play `actions`, a [`Gesture`](super::gesture::Gesture) as it was built, on the window's
    /// own input path. Nothing is aimed or checked: the points are the gesture's.
    ///
    /// Both depths play the plan of [`flui_protocol::input::plan`], lowered by one function
    /// ([`flui_runtime::input_lowering`]). On [`Observed`](super::Observed) the window's agent
    /// plays it at its frame boundaries through the window's input lease, as `input.inject` does,
    /// and the lease keeps what it leaves held for the next step. On [`Unobserved`] the host
    /// delivers it as host input on its virtual clock, a frame at the end of each tick, and then
    /// drains what those frames queued. Nothing keeps held input there between steps: each
    /// sequence starts with nothing held and must let go of what it presses.
    ///
    /// # Panics
    ///
    /// As [`Self::try_perform`] fails.
    #[track_caller]
    pub fn perform(&mut self, actions: &ActionSequence) {
        self.try_perform(actions).or_raise();
    }

    /// Play `actions` on the window's own input path.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window refuses the sequence: a plan it cannot play, input
    /// held by another lease, and on [`Unobserved`], which has no lease to keep it, a sequence
    /// that ends holding a key or a pointer, or whose pointer goes down before a move of its own.
    /// [`TestError::Unanswered`] when the agent never answered.
    #[track_caller]
    pub fn try_perform(&mut self, actions: &ActionSequence) -> Result<(), TestError> {
        let (step, _running) = self.begin("perform", Location::caller());
        match Ends::perform(self.connection_mut(), actions) {
            Ok(()) => Ok(()),
            Err(error) => Err(self.failed(&step, error)),
        }
    }
}

// E2/E3 THROWAWAY: measurement-only accessors, deleted before the final commit.
#[doc(hidden)]
#[allow(
    missing_docs,
    clippy::missing_panics_doc,
    reason = "throwaway measurement accessors"
)]
impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    pub fn e2_host(&mut self) -> &mut crate::host::HeadlessHost {
        self.connection_mut().host_mut().ok().expect("BUG: probe")
    }

    pub fn e2_pipeline(&mut self) -> flui_rendering::pipeline::PipelineCell {
        self.e2_host()
            .ui_runtime()
            .widgets()
            .pipeline_owner()
            .expect("BUG: probe")
    }

    pub fn e2_reassemble(&mut self) {
        self.e2_host().ui_runtime().enter(|ui_runtime| {
            ui_runtime
                .widgets()
                .perform_reassemble(flui_view::dev_reload::ReassembleImage::Kept);
        });
        self.e2_pipeline()
            .with_mut(flui_rendering::pipeline::PipelineOwner::reassemble);
    }
}
