//! [`RasterPhases`]: how long each step of one frame ran on the raster CPU
//! (ADR-0459 §2).
//!
//! A step a frame's path does not have is [`PhaseTime::NotRun`], never zero:
//! an offscreen frame has nothing to plan, blit or present, and says so.

/// The CPU time of one step of a frame, in whole microseconds, or
/// [`Self::NotRun`] when the frame's path has no such step.
///
/// A sum keeps the distinction: `NotRun` plus a time is that time, and
/// `NotRun` plus `NotRun` stays `NotRun`, so two passes of one frame that
/// both skipped a step still report it skipped.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PhaseTime {
    /// The frame's path has no such step.
    #[default]
    NotRun,
    /// The step ran for this many microseconds, rounded down.
    Micros(u64),
}

impl PhaseTime {
    /// The microseconds the step ran; `None` when it did not run.
    #[must_use]
    pub const fn micros(self) -> Option<u64> {
        match self {
            Self::NotRun => None,
            Self::Micros(micros) => Some(micros),
        }
    }
}

impl core::ops::AddAssign for PhaseTime {
    fn add_assign(&mut self, rhs: Self) {
        *self = match (*self, rhs) {
            (Self::NotRun, other) | (other, Self::NotRun) => other,
            (Self::Micros(left), Self::Micros(right)) => Self::Micros(left.saturating_add(right)),
        };
    }
}

/// The CPU time of each step of one frame on the raster side, in the order a
/// window frame runs them.
///
/// Every step is timed by one clock the frame owns, so the steps of a frame
/// never add up to more than the backend's render call that ran them
/// ([`RasterCounters::raster_cpu_us`](crate::RasterCounters::raster_cpu_us)).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RasterPhases {
    /// Planning what the frame redraws: closing its damage over the
    /// backdrop readers and choosing the plan.
    pub plan: PhaseTime,
    /// The walk of the scene and the recording of what it reached.
    pub record: PhaseTime,
    /// Lowering the recorded frame onto its frame graph.
    pub lower: PhaseTime,
    /// Encoding the recorded frame's passes.
    pub replay: PhaseTime,
    /// Copying a retained frame onto the image it presents.
    pub blit: PhaseTime,
    /// Drawing the debug overlays over the presented image.
    pub overlay: PhaseTime,
    /// Handing the frame's command buffers to the queue, the closing
    /// timestamp and its readback included.
    pub submit: PhaseTime,
    /// Acquiring the surface's image and presenting it.
    pub present: PhaseTime,
}

impl RasterPhases {
    /// Every step, in the order a window frame runs them.
    #[must_use]
    pub const fn steps(&self) -> [PhaseTime; 8] {
        [
            self.plan,
            self.record,
            self.lower,
            self.replay,
            self.blit,
            self.overlay,
            self.submit,
            self.present,
        ]
    }

    /// The microseconds of every step that ran, summed.
    #[must_use]
    pub fn total_micros(&self) -> u64 {
        self.steps()
            .iter()
            .filter_map(|step| step.micros())
            .fold(0, u64::saturating_add)
    }

    /// The microseconds of raster CPU work excluding surface acquire/present
    /// (`plan + record + lower + replay + blit + overlay + submit`), or `None`
    /// when none of those steps ran.
    #[must_use]
    pub fn work_micros(&self) -> Option<u64> {
        let mut total: Option<u64> = None;
        for step in [
            self.plan,
            self.record,
            self.lower,
            self.replay,
            self.blit,
            self.overlay,
            self.submit,
        ] {
            if let Some(us) = step.micros() {
                total = Some(total.unwrap_or(0).saturating_add(us));
            }
        }
        total
    }
}

impl core::ops::AddAssign for RasterPhases {
    fn add_assign(&mut self, rhs: Self) {
        self.plan += rhs.plan;
        self.record += rhs.record;
        self.lower += rhs.lower;
        self.replay += rhs.replay;
        self.blit += rhs.blit;
        self.overlay += rhs.overlay;
        self.submit += rhs.submit;
        self.present += rhs.present;
    }
}
