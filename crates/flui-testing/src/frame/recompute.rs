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
    /// It ends any [`Settled`](crate::scenario::Settled) the test held, and the window holds a
    /// frame computed whole after it, whether the comparison held or parted.
    ///
    /// A recomputation that parts writes both captures it compared (ADR-0406 §2): the settled
    /// frame's as the step's, named in the diagnosis, the recomputed one's beside it at
    /// `<step>.recomputed/`, named in [`TestError::Stale`]. Both headers name the
    /// recomputation's step, though each is taken after a settle of its own.
    #[track_caller]
    pub fn recompute(&mut self) -> Recomputation {
        match self.recompute_step(Location::caller()) {
            Ok(recomputation) => recomputation,
            Err(Refused::Parted {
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
            Err(Refused::Other(error)) => self.raise(error),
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
        self.recompute_step(Location::caller())
            .map_err(|refused| match refused {
                Refused::Parted { error, .. } | Refused::Other(error) => error,
            })
    }

    /// The step of [`Self::recompute`] and [`Self::try_recompute`].
    fn recompute_step(
        &mut self,
        caller: &'static Location<'static>,
    ) -> Result<Recomputation, Refused> {
        let (step, _running) = self.begin("recompute", caller);
        drop(self.try_settle()?);
        let settled = self.frame().capture_of_step(step.number());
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
            return Err(Refused::Other(self.not_recomputed(&step)));
        }
        drop(self.try_settle()?);
        let recomputed = self.frame().capture_of_step(step.number());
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
            return Err(Refused::Parted {
                error: TestError::Stale {
                    divergences: Box::new(parted),
                    recomputed_capture: None,
                    diagnosis: Box::new(self.diagnosis(&step, Vec::new(), Vec::new())),
                },
                settled: Box::new(settled),
                recomputed: Box::new(recomputed),
            });
        }
        Ok(Recomputation {
            held: held(&settled, &recomputed, &parted),
            frames,
        })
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

    fn not_recomputed(&mut self, step: &crate::scenario::Step) -> TestError {
        TestError::NotRecomputed {
            diagnosis: Box::new(self.diagnosis(step, Vec::new(), Vec::new())),
        }
    }
}

/// Why a recomputation answered no [`Recomputation`].
enum Refused {
    /// The two captures parted: the error, and the captures it compared.
    Parted {
        error: TestError,
        settled: Box<FrameCapture>,
        recomputed: Box<FrameCapture>,
    },
    /// Any other refusal.
    Other(TestError),
}

impl From<TestError> for Refused {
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

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// Probe only: recompute at the end of the test and append the outcome to the file
    /// `FLUI_PROBE_RECOMPUTE` names, one line per test.
    pub(crate) fn probe_recompute(&mut self) {
        use std::io::Write as _;
        let Some(path) = std::env::var_os("FLUI_PROBE_RECOMPUTE") else {
            return;
        };
        let test = format!("{}::{}", std::env::args().next().unwrap_or_default().rsplit('/').next().unwrap_or_default(), std::thread::current().name().unwrap_or("?"));
        drop(self.try_settle());
        let cross = self
            .connection_mut()
            .host_mut()
            .ok()
            .and_then(|host| {
                let pipeline = host
                    .try_ui_runtime()
                    .and_then(|runtime| runtime.widgets().pipeline_owner())?;
                Some(pipeline.with(|owner| probe_cross_checks(owner)))
            })
            .unwrap_or_else(|| "nopipeline".to_owned());
        let started = std::time::Instant::now();
        let outcome = self.try_recompute();
        let micros = started.elapsed().as_micros();
        let line = match outcome {
            Ok(held) => format!("held\t{}", held.frames),
            Err(TestError::Stale { divergences, .. }) => {
                let mut text = String::new();
                for divergence in &divergences.blamed {
                    text.push_str(&format!(
                        "{:?}@{}: ours=[{}] theirs=[{}]; ",
                        divergence.seam, divergence.line, divergence.ours, divergence.theirs
                    ));
                }
                format!("stale\t{text}")
            }
            Err(error) => format!(
                "refused\t{}",
                error.to_string().lines().next().unwrap_or_default()
            ),
        };
        let line = line.replace('\n', " ");
        let line = format!("{test}\t{micros}\t{line}\t{cross}\n");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Probe only: X4's two cross checks over the committed semantics tree. A semantics node's rect
/// inside its render object's root-space bounds; an actionable node's centre hit-tests to a path
/// that holds its render object.
fn probe_cross_checks(owner: &flui_rendering::pipeline::PipelineOwner) -> String {
    let Some(semantics) = owner.semantics_owner() else {
        return "nosemantics".to_owned();
    };
    let Some(root) = owner.root_id() else {
        return "noroot".to_owned();
    };
    let tree = owner.render_tree();
    let (mut rects, mut outside, mut hits, mut misses) = (0, 0, 0, 0);
    let mut first_outside = String::new();
    let mut first_miss = String::new();
    for (_, node) in semantics.tree().iter() {
        let Some(render) = node.source_render_id() else {
            continue;
        };
        let Some(render_node) = tree.get(render) else {
            continue;
        };
        let Some(size) = render_node.geometry_box() else {
            continue;
        };
        let Some(transform) = owner.transform_to(render, root) else {
            continue;
        };
        let corners = [
            (0.0, 0.0),
            (size.width, 0.0),
            (0.0, size.height),
            (size.width, size.height),
        ]
        .map(|(x, y)| transform.transform_point(x, y));
        let left = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
        let top = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        let right = corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, f64::max);
        let bottom = corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
        let rect = node.rect();
        rects += 1;
        if rect.left() < left - 0.5
            || rect.top() < top - 0.5
            || rect.right() > right + 0.5
            || rect.bottom() > bottom + 0.5
        {
            outside += 1;
            if first_outside.is_empty() {
                first_outside = format!(
                    "{} label={:?} sem=({:.1},{:.1},{:.1},{:.1}) render=({left:.1},{top:.1},{right:.1},{bottom:.1})",
                    render_node.kind(),
                    node.label(),
                    rect.left(),
                    rect.top(),
                    rect.right(),
                    rect.bottom()
                );
            }
        }
        if node.config().actions_as_bits() != 0 && rect.width() > 0.0 && rect.height() > 0.0 {
            hits += 1;
            let centre = rect.center();
            let mut result = flui_interaction::pointer::HitTestResult::new();
            owner.hit_test(
                flui_foundation::geometry::Offset::new(centre.x, centre.y),
                flui_interaction::events::PointerKind::Mouse,
                &mut result,
            );
            if !result.path().iter().any(|entry| entry.target == render) {
                misses += 1;
                if first_miss.is_empty() {
                    let path = result
                        .path()
                        .iter()
                        .take(4)
                        .filter_map(|entry| tree.get(entry.target).map(|n| n.kind()))
                        .collect::<Vec<&str>>()
                        .join(">");
                    first_miss = format!(
                        "{} label={:?} at ({:.1},{:.1}) path={path}",
                        render_node.kind(),
                        node.label(),
                        centre.x,
                        centre.y
                    );
                }
            }
        }
    }
    format!("rects={rects} outside={outside} hits={hits} misses={misses}\t{first_outside}\t{first_miss}")
}
