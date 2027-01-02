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

use flui_protocol::client::SETTLE_LIMIT;
use flui_protocol::report::{Check, Outcome, UnpassedCheck};
use flui_protocol::wait::WaitEnd;

use super::{CapturedImage, CapturedRenderer, Divergences, FrameCapture, Seam};
use crate::scenario::{Headless, StepCapture, Target, TestError, Tester};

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
    /// It ends any [`StillFrame`](crate::scenario::StillFrame) the test held, and the window holds
    /// a frame computed whole after it, whether the comparison held or parted.
    ///
    /// A recomputation that parts writes both captures it compared (ADR-0406 §2): the settled
    /// frame's as the step's, named in the diagnosis, the recomputed one's beside it at
    /// `<step>.recomputed/`, named in [`TestError::Stale`]. Both headers name the
    /// recomputation's step, though each is taken after a settle of its own.
    #[track_caller]
    pub fn recompute(&mut self) -> Recomputation {
        match self.recompute_step(Location::caller()) {
            Ok(recomputation) => recomputation,
            Err(RecomputeRefusal::Parted {
                mut error,
                settled,
                recomputed,
            }) => {
                let step = error.diagnosis().step;
                // The settled capture is the step's; the recomputed one is beside it.
                let written = self.write_taken(step, "", &settled);
                let beside = self.write_taken(step, ".recomputed", &recomputed);
                if let TestError::Stale {
                    recomputed_capture, ..
                } = &mut error
                {
                    *recomputed_capture = Some(beside);
                }
                error.diagnosis_mut().capture = Some(written);
                error.raise()
            }
            Err(RecomputeRefusal::Other(error)) => self.raise(error),
        }
    }

    /// [`Self::recompute`], answering what it found.
    ///
    /// # Errors
    ///
    /// [`TestError::Stale`] with the seams the two captures part at,
    /// [`TestError::NotDrawn`] when the window's renderer gave no image of either frame,
    /// [`TestError::NotRecomputed`] when the window would present no frame for the reassemble
    /// (it is hidden) or its UI runtime refused the request (its command inbox is full), and the
    /// errors of [`try_settle`](Self::try_settle), which answer a closed window.
    #[track_caller]
    pub fn try_recompute(&mut self) -> Result<Recomputation, TestError> {
        self.recompute_step(Location::caller())
            .map_err(|recompute_refusal| match recompute_refusal {
                RecomputeRefusal::Parted { error, .. } | RecomputeRefusal::Other(error) => error,
            })
    }

    /// The step of [`Self::recompute`] and [`Self::try_recompute`].
    fn recompute_step(
        &mut self,
        caller: &'static Location<'static>,
    ) -> Result<Recomputation, RecomputeRefusal> {
        let (step, _running) = self.begin("recompute", caller);
        drop(self.try_settle()?);
        let settled = self.captured(&step, CapturedImage::Kept)?;
        // A window that would present nothing is refused before the reassemble is sent: one
        // applied unseen would make the frame the window presents once shown a frame computed
        // whole, which the next recomputation would take for the settled one.
        if !self.connection_of_step().send_reassemble() {
            return Err(RecomputeRefusal::Other(self.not_recomputed(&step)));
        }
        drop(self.try_settle()?);
        // The engine is recomputed with the tree: the image is the scene drawn whole by a renderer
        // that kept nothing (ADR-0406 §5).
        let recomputed = self.captured(&step, CapturedImage::FromNothing)?;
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
            return Err(RecomputeRefusal::Parted {
                error: TestError::Stale {
                    divergences: Box::new(parted),
                    recomputed_capture: None,
                    diagnosis: Box::new(self.diagnosis(&step, Vec::new(), Vec::new())),
                },
                settled: Box::new(settled),
                recomputed: Box::new(recomputed),
            });
        }
        let recomputation = Recomputation {
            held: held(&settled, &recomputed, &parted),
            frames,
        };
        Ok(self.returned(&step, recomputation))
    }

    /// Write `capture`, taken earlier in `step`, to the step's directory, `suffix` appended,
    /// contained as the step's own capture is.
    fn write_taken(&self, step: u64, suffix: &str, capture: &FrameCapture) -> StepCapture {
        let path = match self.capture_directory(step, suffix) {
            Ok(path) => path,
            Err(refusal) => return refusal,
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::scenario::capture::contained(path, |path| match capture.write(&path) {
                Ok(()) => StepCapture::Written { path },
                Err(error) => StepCapture::Refused {
                    path,
                    reason: error.to_string(),
                },
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (path, capture);
            StepCapture::NoFiles
        }
    }

    /// The window's capture under `step`, refused where its renderer holds no image to compare.
    fn captured(
        &mut self,
        step: &crate::scenario::Step,
        image: CapturedImage,
    ) -> Result<FrameCapture, RecomputeRefusal> {
        let capture = self.frame().capture_of_step(step.number(), image);
        if let CapturedRenderer::Refused(reason) = &capture.taken_on().renderer {
            return Err(RecomputeRefusal::Other(TestError::NotDrawn {
                reason: reason.clone(),
                diagnosis: Box::new(self.diagnosis(step, Vec::new(), Vec::new())),
            }));
        }
        Ok(capture)
    }

    fn not_recomputed(&mut self, step: &crate::scenario::Step) -> TestError {
        TestError::NotRecomputed {
            diagnosis: Box::new(self.diagnosis(step, Vec::new(), Vec::new())),
        }
    }
}

/// The variable that has the end of every headless test hold its tree to its recomputation.
const AT_THE_END: &str = "FLUI_TEST_RECOMPUTE";

impl<S> Headless<S> {
    /// Send the reassemble a hot reload sends. `false`, with nothing sent, where the window would
    /// present no frame for it or its command inbox is full.
    fn send_reassemble(&mut self) -> bool {
        self.host_mut().is_ok_and(|host| {
            host.primary_presents()
                && host.try_ui_runtime().is_some_and(|ui_runtime| {
                    ui_runtime.command_sender().request_reassemble().is_ok()
                })
        })
    }

    /// The `recompute` check of a test's end, made with `FLUI_TEST_RECOMPUTE` set to anything but
    /// an empty value: the settled frame is the frame a reassemble computes whole.
    ///
    /// A window that still has work, presents no frame, or whose renderer gives no image has
    /// nothing to compare, and the checks of the end that read it say so.
    pub(crate) fn stale_at_the_end(&mut self) -> Option<UnpassedCheck> {
        if std::env::var_os(AT_THE_END).is_none_or(|asked| asked.is_empty())
            || !self.host()?.unsettled_causes().is_empty()
        {
            return None;
        }
        let drawn = |capture: &FrameCapture| {
            !matches!(capture.taken_on().renderer, CapturedRenderer::Refused(_))
        };
        let settled = self.capture(0, CapturedImage::Kept);
        if !drawn(&settled) || !self.send_reassemble() {
            return None;
        }
        let waited = self.settle_on_host(SETTLE_LIMIT).ok()?;
        let reason = if waited.end == WaitEnd::Satisfied {
            let recomputed = self.capture(0, CapturedImage::FromNothing);
            if !drawn(&recomputed) {
                return None;
            }
            let parted = settled
                .divergence(&recomputed)
                .expect("BUG: a scenario's window keeps the size and scale it was built to");
            if parted.blamed.is_empty() {
                return None;
            }
            let lines = parted.blamed.iter().map(|parted| format!("\n{parted}"));
            format!(
                "the frame computed whole parts from the settled frame{}",
                lines.collect::<String>()
            )
        } else {
            format!("the application did not settle within {SETTLE_LIMIT:?} of its reassemble")
        };
        UnpassedCheck::try_from_check(Check::new("recompute", Outcome::Failed { reason }))
    }
}

/// Why a recomputation answered no [`Recomputation`].
enum RecomputeRefusal {
    /// The two captures parted: the error, and the captures it compared.
    Parted {
        error: TestError,
        settled: Box<FrameCapture>,
        recomputed: Box<FrameCapture>,
    },
    /// Any other refusal.
    Other(TestError),
}

impl From<TestError> for RecomputeRefusal {
    fn from(error: TestError) -> Self {
        Self::Other(error)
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

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use flui_painting::styling::Color;
    use flui_protocol::wait::UnsettledReason;
    use flui_view::background::{Background, BackgroundCapability};
    use flui_view::prelude::*;
    use flui_widgets::{ColoredBox, SizedBox};

    use super::Seam;
    use crate::scenario::{TestError, Tester};

    /// A scene that lost what a patch published is the frame before it under a tree that has
    /// moved on: its records are those of a window mounted with the new tree but `Scene`, and the
    /// recomputation blames `Scene` alone, by the line of the layer's draw record
    /// that kept the earlier colour, and mends it.
    ///
    /// Fails if a capture's `Scene` is read from the tree instead of the scene the window was
    /// presented, or if a reassemble publishes nothing where the tree paints what it painted.
    #[test]
    fn a_stale_scene_node_is_named_at_the_scene() {
        let shaded = |red| SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::rgb(red, 0, 0)));
        let mut t = Tester::mount(shaded(0));
        let host = t.connection().host().expect("the window is open");
        host.plant_stale_scene(host.primary_window());
        t.replace_root(shaded(255));
        drop(t.settle());

        let whole = Tester::mount(shaded(255)).frame().capture();
        let stale = t.frame().capture();
        let moved = whole.seams().iter();
        let moved = moved.filter(|seam| whole.record(**seam) != stale.record(**seam));
        assert_eq!(moved.collect::<Vec<&Seam>>(), [&Seam::Scene]);

        let error = t.try_recompute();
        let Err(TestError::Stale { divergences, .. }) = &error else {
            panic!("the recomputation answered {error:?}");
        };
        let [parted] = divergences.blamed.as_slice() else {
            panic!("one seam is blamed, not {divergences:?}");
        };
        assert_eq!(parted.seam, Seam::Scene, "{parted}");
        assert!(
            parted.ours.contains("r: 0.0") && parted.theirs.contains("r: 1.0"),
            "the line is the box's: {parted}"
        );
        drop(error);
        assert!(t.recompute().held.contains(&Seam::Scene), "mended");
    }

    /// Hands the test the background work of the application it is mounted in, and counts its
    /// builds.
    #[derive(Clone, StatefulView)]
    struct Loads(Rc<Loading>);

    #[derive(Default)]
    struct Loading {
        background: RefCell<Option<Background>>,
        builds: Cell<u32>,
    }

    struct Loaded;

    impl StatefulView for Loads {
        type State = Loaded;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            *self.0.background.borrow_mut() = ctx.capability::<BackgroundCapability>().ok();
            Loaded
        }
    }

    impl ViewState<Loads> for Loaded {
        fn build(&self, view: &Loads, _ctx: &dyn BuildContext) -> impl IntoView {
            view.0.builds.set(view.0.builds.get() + 1);
            SizedBox::new(40.0, 20.0)
        }
    }

    /// Background work the test holds stays held through a recomputation: the verb's settle
    /// ends as [`Tester::try_settle`] does, naming the work, before a reassemble is sent, and
    /// the work runs once the test releases it.
    ///
    /// Fails if the verb runs the held work to have a settled frame, or if it reassembles and
    /// compares over a settle that did not end.
    #[test]
    fn held_background_work_stays_held_through_a_recomputation() {
        let loading = Rc::new(Loading::default());
        let mut t = Tester::mount(Loads(Rc::clone(&loading)));
        drop(t.settle());
        t.connection_of_step()
            .host_mut()
            .expect("the window is open")
            .hold_background();
        let mut task = loading
            .background
            .borrow()
            .as_ref()
            .expect("the headless host runs background work")
            .compute(|| 1);
        let builds = loading.builds.get();

        let error = t.try_recompute();
        let Err(TestError::NotSettled { diagnosis, .. }) = &error else {
            panic!("the recomputation answered {error:?}");
        };
        let reasons = diagnosis.unsettled.iter().map(|cause| cause.reason);
        assert_eq!(
            reasons.collect::<Vec<UnsettledReason>>(),
            [UnsettledReason::Background]
        );
        assert_eq!(task.poll(), None, "the work is still held");
        assert_eq!(loading.builds.get(), builds, "no reassemble was sent");

        t.connection_of_step()
            .host_mut()
            .expect("the window is open")
            .release_background();
        assert!(t.recompute().held.contains(&Seam::Scene));
        assert_eq!(task.poll(), Some(Ok(1)), "the released work ran");
        assert_eq!(loading.builds.get(), builds + 1, "one reassemble");
    }
}
