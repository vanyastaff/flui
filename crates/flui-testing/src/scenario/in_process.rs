//! What only a [`Tester`] of the in-process [`Headless`] connection has (ADR-0400 §4): a mount
//! with no agent, a measured window over the tester's own steps, a replacement of the root view,
//! a resize of the window over frames, and a [`Gesture`] played as it was built, on either depth. The reads of its frame are
//! [`crate::frame`]'s.
//!
//! [`Gesture`]: super::gesture::Gesture

use std::num::NonZeroU32;
use std::panic::Location;

use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_platform::WindowExtent;
use flui_platform::testing::MemoryStorage;
use flui_protocol::input::ActionSequence;
use flui_view::{IntoView, ViewExt as _};

use super::capture::OpenWindow;
use super::error::TestError;
use super::headless::{Headless, UnobservedWindow};
use super::target::Target;
use super::target::sealed::Ends;
use super::tester::Tester;
use super::window::TestWindow;
use crate::FrameReport;
use crate::host::WorkTotals;
use crate::perf::{WindowMeasure, measure};

impl Tester<Headless<UnobservedWindow>> {
    /// Mount `view` in `window` with no agent attached (ADR-0400 §1): the state a cost scenario
    /// measures, where the agent's journal and its work after each frame are not part of the
    /// counts. Its first frame is presented.
    ///
    /// The tester pumps, reads its frame through [`Tester::frame`], measures through
    /// [`Tester::measure`] and plays a gesture as it was built through [`Tester::perform`], as
    /// host input on its clock; it finds, aims and expects nothing, since nothing resolves a
    /// locator. Its end settles, unmounts, releases and reads the [ledger](Self::ledger) and what
    /// is left behind (causes still running, nodes left in the window's trees); it audits
    /// nothing, as no agent reads the window's semantics.
    ///
    /// # Panics
    ///
    /// When a registration of `window` conflicts with another, or the first frame fails.
    #[track_caller]
    #[must_use]
    pub fn mount_unobserved(view: impl IntoView, window: impl Into<TestWindow>) -> Self {
        let window = window.into();
        let connection = Headless::mount_unobserved(view, &window);
        let id = connection.window_id();
        Self::over(connection, id)
    }
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// The storage this run reads and writes, or `None` when mounted
    /// [`without_storage`](TestWindow::without_storage) or after the test has ended.
    #[must_use]
    pub fn storage(&self) -> Option<&MemoryStorage> {
        self.connection().storage()
    }

    /// Whether the window has closed: at once, once what held its close was released or decided,
    /// or because the session ended.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.connection().is_closed()
    }

    /// Kill the running application without normal quit, close-guard, or session-end delivery,
    /// returning its [`MemoryStorage`] (if mounted with storage) so the caller can launch a new
    /// [`Tester`] over the same storage.
    ///
    /// No composition is committed, no close guard or session-end listener runs, and any write
    /// accepted by this run that had not landed yet (including writes held in storage or writes
    /// attempted during teardown) is cancelled before the runtime drops. The old run is dropped
    /// before this method returns.
    ///
    /// # Panics
    ///
    /// When code in the dropped runtime's teardown panics. The run's uncommitted writes are
    /// cancelled before teardown runs.
    #[must_use]
    pub fn kill(mut self) -> Option<MemoryStorage> {
        self.mark_ended();
        let storage = self.connection_of_step().kill();
        drop(self);
        storage
    }
    /// Run `steps` in a perf window and return what they cost and did ([`WindowMeasure`]). The
    /// [cost](WindowMeasure::cost) is [`crate::perf::measure`]'s (ADR-0396 §1): what the steps
    /// asked of the heap on this thread, and the window a hold that counts instructions runs again
    /// under callgrind. The [report](WindowMeasure::report) is the difference of the window's
    /// running totals read when it opens and when it closes, outside the counted window: every
    /// frame the steps ran (a pump's, an action's, an `expect`'s, a settle's) and the work of input
    /// outside any frame, its hit test among it. The [frame's report](crate::frame::Frame::report)
    /// stays the work of the last move of the clock.
    ///
    /// None of the tester's own bookkeeping is counted: its journal of the steps and its reports
    /// of their frames are kept in storage made with the tester, so they ask nothing inside the
    /// window. An attached agent's work is counted, which is why a cost scenario mounts with
    /// [`Tester::mount_unobserved`]. With `FLUI_TEST_CAPTURE_EVERY` set, the steps write no
    /// capture inside the window: its last step, when it returned and nothing moved the frame
    /// after it, writes its capture once the window closes, before a panic of `steps` resumes.
    ///
    /// The counterpart in Flutter 3.50.1 is `traceAction`, whose timeline a benchmark reads in
    /// time; FLUI counts, so a baseline is held exactly.
    pub fn measure(&mut self, steps: impl FnOnce(&mut Self)) -> WindowMeasure {
        // With every step's capture on, the steps write none inside the window, and its last
        // step, when it returned and no step began after it, writes its capture once the window
        // closes (ADR-0406 §2): after the steps return, and before their panic resumes, since a
        // failed assertion on what the step returned is when its capture is read.
        let window = self.capture_window();
        let opened = self.work_totals();
        let mut steps_panic = FirstPanic::new();
        let cost = steps_panic.contain(|| measure(|| steps(self)).1);
        // Steps that panicked report nothing: their panic resumes below. A window whose host
        // had no window at either end reports `None`, never zero work.
        let report = match (&cost, opened, self.work_totals()) {
            (Some(_), Some(opened), Some(closed)) => {
                let mut report = FrameReport::default();
                closed.report_since_into(&opened, &mut report);
                Some(report)
            }
            _ => None,
        };
        if let Some(step) = window.and_then(OpenWindow::close) {
            self.write_returned(step);
        }
        steps_panic.resume();
        WindowMeasure::new(
            cost.expect("BUG: steps that return leave the window's cost"),
            report,
        )
    }

    /// The running totals of the tester's window, while its host has one.
    fn work_totals(&self) -> Option<WorkTotals> {
        self.connection()
            .host()
            .and_then(crate::host::HeadlessHost::work_totals)
    }

    /// Replace the view the test mounted with `view` and present the next frame: at once, or
    /// when a dropped frame's retry is due. A view of the type and key of the one it replaces
    /// updates the mounted element in place and keeps its state, as a parent's rebuild does; any
    /// other view replaces the tree, disposing the state of the one it replaces. The frame's work
    /// is [`Frame::report`](crate::frame::Frame::report)'s, as after a pump.
    ///
    /// The counterpart in Flutter 3.50.1 is `WidgetTester.pumpWidget`. A device has no such step,
    /// since nothing replaces a running application's root, so a scenario over a [`Connection`]
    /// cannot call it.
    ///
    /// [`Connection`]: super::Connection
    ///
    /// # Panics
    ///
    /// With the first failure the frame raised, a `dispose` or `Drop` of the replaced tree
    /// among them, or when the test has ended.
    #[track_caller]
    pub fn replace_root(&mut self, view: impl IntoView) {
        let (step, _running) = self.begin("replace_root", Location::caller());
        let view = view.into_view().boxed();
        if let Err(error) = self.connection_of_step().replace_root(view) {
            let error = self.failed(&step, error);
            self.raise(error);
        }
        self.returned(&step, ());
    }

    /// Resize the window to `width` by `height` logical pixels over `frames` frames, as a user's
    /// drag of its edge does, its scale kept: before each frame the window takes the next size
    /// on the straight line from the current one, and the last frame is at the new size. Each
    /// size reaches the UI runtime by the path a runner's resize takes, the window's state
    /// notification and then its metrics, so the application lays out at it as it would on a
    /// device, with nothing of the test's own in its tree. The frames' work is
    /// [`Frame::report`](crate::frame::Frame::report)'s, as after a pump.
    ///
    /// The counterpart in Flutter 3.50.1 is setting `tester.view.physicalSize` and pumping; there
    /// the size jumps, here it moves over the frames a resize spans.
    ///
    /// # Panics
    ///
    /// As [`Self::try_resize`] fails.
    #[track_caller]
    pub fn resize(&mut self, width: u32, height: u32, frames: NonZeroU32) {
        let result = self.try_resize(width, height, frames);
        self.raised(result);
    }

    /// Resize the window to `width` by `height` logical pixels over `frames` frames.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] with `invalid_argument` when the new size has no drawable area at
    /// the window's scale (a side below one device pixel, or past `i32` device pixels); the
    /// window keeps its size. A panic a frame raised unwinds, as from [`Self::pump`].
    #[track_caller]
    pub fn try_resize(
        &mut self,
        width: u32,
        height: u32,
        frames: NonZeroU32,
    ) -> Result<(), TestError> {
        let (step, _running) = self.begin("resize", Location::caller());
        let to = WindowExtent::try_new(Size::new(f64::from(width), f64::from(height)))
            .expect("BUG: a side in whole pixels is finite and not negative");
        match self.connection_of_step().resize(to, frames) {
            Ok(()) => {
                self.returned(&step, ());
                Ok(())
            }
            Err(error) => Err(self.failed(&step, error)),
        }
    }

    /// Play `actions`, a [`Gesture`](super::gesture::Gesture) as it was built, on the window's
    /// own input path. Nothing is aimed or checked: the points are the gesture's.
    ///
    /// Both depths play the plan of [`flui_protocol::input::plan`], lowered by one function
    /// ([`flui_runtime::input_lowering`]). On [`ObservedWindow`](super::ObservedWindow) the
    /// window's agent plays it at its frame boundaries through the window's driver lease, as
    /// `input.inject` does, and the lease keeps what it leaves held for the next step. On
    /// [`UnobservedWindow`] the host delivers it as host input on its virtual clock, a frame at the
    /// end of each tick, and then drains what those frames queued. Nothing keeps held input there
    /// between steps: each sequence starts with nothing held and must let go of what it presses.
    ///
    /// # Panics
    ///
    /// As [`Self::try_perform`] fails.
    #[track_caller]
    pub fn perform(&mut self, actions: &ActionSequence) {
        let result = self.try_perform(actions);
        self.raised(result);
    }

    /// Play `actions` on the window's own input path.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window refuses the sequence: a plan it cannot play, input
    /// held by another lease, and on [`UnobservedWindow`], which keeps nothing between sequences,
    /// one that ends holding a key, a pointer or a scroll or trackpad gesture under way, or whose
    /// pointer goes down before a move of its own.
    /// [`TestError::Unanswered`] when the agent never answered.
    #[track_caller]
    pub fn try_perform(&mut self, actions: &ActionSequence) -> Result<(), TestError> {
        let (step, _running) = self.begin("perform", Location::caller());
        match Ends::perform(self.connection_of_step(), actions) {
            Ok(()) => {
                self.returned(&step, ());
                Ok(())
            }
            Err(error) => Err(self.failed(&step, error)),
        }
    }
}
