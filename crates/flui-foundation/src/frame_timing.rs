//! Where the time of one frame went on the raster side, step by step and GPU
//! pass by GPU pass, for a reader that draws it on a time line (ADR-0459 §5).
//!
//! [`RasterPhases`](crate::RasterPhases) and [`GpuFrameTime`](crate::GpuFrameTime)
//! say how long and come with every frame. These say when as well, own a list
//! each, and are made only while somebody asked for them.

use std::time::Duration;

use web_time::Instant;

use crate::epoch::FrameEpoch;

/// One step of a frame on the raster CPU, in the order a window frame first
/// runs them.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RasterStep {
    /// Planning what the frame redraws.
    Plan,
    /// The walk of the scene and the recording of what it reached.
    Record,
    /// Lowering the recorded frame onto its frame graph.
    Lower,
    /// Encoding the recorded frame's passes.
    Replay,
    /// Copying a retained frame onto the image it presents.
    Blit,
    /// Drawing the debug overlays over the presented image.
    Overlay,
    /// Handing the frame's command buffers to the queue.
    Submit,
    /// Acquiring the surface's image, and presenting it.
    Present,
}

impl RasterStep {
    /// The step's name, as its `tracing` span on `flui.raster` has it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Record => "record",
            Self::Lower => "lower",
            Self::Replay => "replay",
            Self::Blit => "blit",
            Self::Overlay => "overlay",
            Self::Submit => "submit",
            Self::Present => "present",
        }
    }
}

/// One stretch of time a frame spent in one step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct StepSpan {
    /// The step that ran.
    pub step: RasterStep,
    /// When it began.
    pub began: Instant,
    /// How long it ran.
    pub spent: Duration,
}

impl StepSpan {
    /// `step`, which ran for `spent` from `began`.
    #[must_use]
    pub const fn new(step: RasterStep, began: Instant, spent: Duration) -> Self {
        Self { step, began, spent }
    }
}

/// When each step of one frame ran on the raster CPU.
///
/// A step can have several spans, none over another: a window's image is
/// acquired before the frame is recorded and presented after its submission,
/// both of them [`RasterStep::Present`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RasterSteps {
    /// The epoch of the frame.
    pub epoch: FrameEpoch,
    /// The frame's spans, in the order they began.
    pub spans: Vec<StepSpan>,
}

impl RasterSteps {
    /// The `spans` of the frame stamped `epoch`.
    #[must_use]
    pub const fn new(epoch: FrameEpoch, spans: Vec<StepSpan>) -> Self {
        Self { epoch, spans }
    }
}

/// One render pass of a frame on the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuPassTime {
    /// What the pass draws; empty for one that has no name.
    pub label: &'static str,
    /// When it began, from the begin of the frame's earliest pass.
    pub begin: Duration,
    /// When it ended, on the same clock. Passes may run side by side.
    pub end: Duration,
}

impl GpuPassTime {
    /// The pass `label`, which ran from `begin` to `end`.
    #[must_use]
    pub const fn new(label: &'static str, begin: Duration, end: Duration) -> Self {
        Self { label, begin, end }
    }

    /// How long the pass ran.
    #[must_use]
    pub const fn spent(&self) -> Duration {
        self.end.saturating_sub(self.begin)
    }
}

/// When each render pass of one frame ran on the GPU.
///
/// The GPU's clock and the CPU's are not compared: `submitted_at` is a bound
/// no pass can have begun before.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuPassTimes {
    /// The epoch of the frame.
    pub epoch: FrameEpoch,
    /// The last instant before the queue was handed the frame.
    pub submitted_at: Instant,
    /// The passes that were timed, in the order they began.
    pub passes: Vec<GpuPassTime>,
    /// Whether every pass the frame stamped is among them. One is missing
    /// where the driver wrote no stamp, where its clock did not move between
    /// the two, or where the frame has more passes than are timed. Never stamped,
    /// so not counted: the debug overlays' pass, and the passes of a second
    /// encoding, after a present the surface called suboptimal.
    pub is_complete: bool,
}

impl GpuPassTimes {
    /// The `passes` of the frame stamped `epoch`, handed to the queue at
    /// `submitted_at`: all of them where `is_complete`.
    #[must_use]
    pub const fn new(
        epoch: FrameEpoch,
        submitted_at: Instant,
        passes: Vec<GpuPassTime>,
        is_complete: bool,
    ) -> Self {
        Self {
            epoch,
            submitted_at,
            passes,
            is_complete,
        }
    }
}

/// What a frame that was asked for its time line has to tell: its CPU steps
/// once it was presented or owed nothing, and its GPU passes a frame or two later, where the
/// device times them. The two are matched by [`epoch`](Self::epoch).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameTiming {
    /// The frame's steps on the raster CPU.
    Steps(RasterSteps),
    /// The frame's passes on the GPU.
    Passes(GpuPassTimes),
}

impl FrameTiming {
    /// The epoch of the frame it tells of.
    #[must_use]
    pub const fn epoch(&self) -> FrameEpoch {
        match self {
            Self::Steps(steps) => steps.epoch,
            Self::Passes(passes) => passes.epoch,
        }
    }
}
