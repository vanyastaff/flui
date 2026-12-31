//! How long the stages of a frame took, which is what says whether it came in time.

use flui_protocol::perf::BudgetSource;
use flui_protocol::timeline::WorkKind;

use super::{Lane, Segment, TimeLine};

/// What a frame may take where nobody knows the display: 60 a second.
const ASSUMED_BUDGET_US: f64 = 1e6 / 60.0;

/// How long each stage of a frame took.
///
/// They run beside one another, so each has the time of a frame to itself, and the longest says how
/// often a frame can come.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Stages {
    /// Its build, layout and paint, and what the thread that does them did beside.
    pub work_us: f64,
    /// Its raster; `None` while the engine told nothing of it.
    pub raster_us: Option<f64>,
    /// Its passes on the GPU; `None` while the engine told nothing of them.
    pub gpu_us: Option<f64>,
}

impl Stages {
    /// The stage that took the longest and how long it did: a lane of the engine, or `None` for the
    /// work of the owners.
    #[must_use]
    pub fn longest(&self) -> (Option<Lane>, f64) {
        let engine = [(Lane::Raster, self.raster_us), (Lane::Gpu, self.gpu_us)];
        let engine = engine.map(|(lane, us)| (Some(lane), us.unwrap_or(0.0)));
        (engine.into_iter()).fold((None, self.work_us), |longest, stage| {
            if stage.1 > longest.1 { stage } else { longest }
        })
    }
}

impl Segment {
    /// How long each stage of its frame took, the first time the frame was drawn.
    #[must_use]
    pub fn stages(&self) -> Stages {
        // The event of the whole run is over all the others.
        let mut bars = self.bars.iter().rev();
        let whole = bars.find(|bar| bar.kind == WorkKind::Phase);
        let engine_us = |lane| {
            let steps = self.first_steps().filter(|step| step.lane == lane);
            steps
                .map(|step| step.spent_us as f64)
                .reduce(|sum, spent| sum + spent)
        };
        Stages {
            work_us: whole.map_or(0.0, |bar| bar.spent_us),
            raster_us: engine_us(Lane::Raster),
            gpu_us: engine_us(Lane::Gpu),
        }
    }
}

impl TimeLine {
    /// How long a stage of a frame may take, in microseconds, and who says so: the display the window
    /// was on as it was read last, or nobody, and then it is 60 frames a second.
    #[must_use]
    pub fn budget_us(&self) -> (f64, BudgetSource) {
        match self.period_us {
            Some(period) if period > 0 => (period as f64, BudgetSource::Display),
            _ => (ASSUMED_BUDGET_US, BudgetSource::Assumed),
        }
    }
}
