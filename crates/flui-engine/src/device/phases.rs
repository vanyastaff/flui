//! A frame's phase clock (ADR-0459 §2): the CPU time of each step of one
//! frame, and the `info` spans on `flui.raster` that mark the same steps for
//! a subscriber.
//!
//! The clock belongs to one draw of one slot: [`crate::GpuContext`] makes one
//! for each draw, so a lent frame's steps, or a frame drawn while another was
//! not shown, never reach the report of the frame after it. A step the
//! frame's path never runs stays [`PhaseTime::NotRun`].

use std::time::Duration;

use flui_foundation::{PhaseTime, RasterPhases};

/// One step of a frame, in the order a window frame runs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Plan,
    Record,
    Lower,
    Replay,
    Blit,
    Overlay,
    Submit,
    Present,
}

impl Phase {
    const fn index(self) -> usize {
        match self {
            Self::Plan => 0,
            Self::Record => 1,
            Self::Lower => 2,
            Self::Replay => 3,
            Self::Blit => 4,
            Self::Overlay => 5,
            Self::Submit => 6,
            Self::Present => 7,
        }
    }

    /// An `info` span on `flui.raster` for the step, entered by the code that
    /// runs it: a release build keeps it (`release-max-level-info`), and a
    /// subscriber that does not enable the target pays the callsite's cached
    /// interest check.
    pub(crate) fn span(self) -> tracing::Span {
        match self {
            Self::Plan => tracing::info_span!(target: "flui.raster", "plan"),
            Self::Record => tracing::info_span!(target: "flui.raster", "record"),
            Self::Lower => tracing::info_span!(target: "flui.raster", "lower"),
            Self::Replay => tracing::info_span!(target: "flui.raster", "replay"),
            Self::Blit => tracing::info_span!(target: "flui.raster", "blit"),
            Self::Overlay => tracing::info_span!(target: "flui.raster", "overlay"),
            Self::Submit => tracing::info_span!(target: "flui.raster", "submit"),
            Self::Present => tracing::info_span!(target: "flui.raster", "present"),
        }
    }
}

/// The time each step of one draw spent, summed over the passes of the draw.
#[derive(Debug, Default)]
pub(crate) struct PhaseClock {
    spent: [Option<Duration>; 8],
}

impl PhaseClock {
    /// Adds `spent` to `phase`, which now ran.
    pub(crate) fn add(&mut self, phase: Phase, spent: Duration) {
        let total = self.spent[phase.index()].get_or_insert(Duration::ZERO);
        *total = total.saturating_add(spent);
    }

    /// Adds the time since `started` to `phase`.
    pub(crate) fn since(&mut self, phase: Phase, started: web_time::Instant) {
        self.add(phase, started.elapsed());
    }

    /// The steps in whole microseconds, each rounded down, so they never add
    /// up to more than the time they were measured in.
    pub(crate) fn phases(&self) -> RasterPhases {
        let time = |phase: Phase| {
            self.spent[phase.index()].map_or(PhaseTime::NotRun, |spent| {
                PhaseTime::Micros(u64::try_from(spent.as_micros()).unwrap_or(u64::MAX))
            })
        };
        let mut phases = RasterPhases::default();
        phases.plan = time(Phase::Plan);
        phases.record = time(Phase::Record);
        phases.lower = time(Phase::Lower);
        phases.replay = time(Phase::Replay);
        phases.blit = time(Phase::Blit);
        phases.overlay = time(Phase::Overlay);
        phases.submit = time(Phase::Submit);
        phases.present = time(Phase::Present);
        phases
    }
}

/// What a frame's content step spent recording and lowering, measured where
/// the painter runs them; the rest of the content step is its replay.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ContentPhases {
    record: Option<Duration>,
    lower: Option<Duration>,
}

impl ContentPhases {
    /// The walk and recording ran for `spent`.
    pub(crate) fn record(&mut self, spent: Duration) {
        let total = self.record.get_or_insert(Duration::ZERO);
        *total = total.saturating_add(spent);
    }

    /// The frame graph's lowering ran for `spent`.
    pub(crate) fn lower(&mut self, spent: Duration) {
        let total = self.lower.get_or_insert(Duration::ZERO);
        *total = total.saturating_add(spent);
    }

    /// Adds a content step of `content` to `clock`: its recording, its
    /// lowering, and the rest as its replay. Leaves the record empty.
    pub(crate) fn settle_into(&mut self, clock: &mut PhaseClock, content: Duration) {
        let Self { record, lower } = std::mem::take(self);
        let mut rest = content;
        for (phase, spent) in [(Phase::Record, record), (Phase::Lower, lower)] {
            if let Some(spent) = spent {
                let spent = spent.min(rest);
                rest = rest.saturating_sub(spent);
                clock.add(phase, spent);
            }
        }
        clock.add(Phase::Replay, rest);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use flui_foundation::PhaseTime;

    use super::{ContentPhases, Phase, PhaseClock};

    /// A content step splits into its recording, its lowering and the rest
    /// as replay, never past the step's own time, and the steps it did not
    /// run stay not run.
    #[test]
    fn a_content_step_splits_into_record_lower_and_replay() {
        let mut clock = PhaseClock::default();
        let mut content = ContentPhases::default();
        content.record(Duration::from_micros(300));
        content.lower(Duration::from_micros(200));
        content.settle_into(&mut clock, Duration::from_micros(1_000));
        let phases = clock.phases();
        assert_eq!(phases.record, PhaseTime::Micros(300));
        assert_eq!(phases.lower, PhaseTime::Micros(200));
        assert_eq!(phases.replay, PhaseTime::Micros(500));
        assert_eq!(phases.plan, PhaseTime::NotRun);
        assert_eq!(phases.blit, PhaseTime::NotRun);
        assert_eq!(phases.present, PhaseTime::NotRun);

        // Measured apart, record and lower may round past the step: they
        // are clamped to it.
        let mut clock = PhaseClock::default();
        content.record(Duration::from_micros(900));
        content.lower(Duration::from_micros(900));
        content.settle_into(&mut clock, Duration::from_micros(1_000));
        assert_eq!(clock.phases().total_micros(), 1_000);

        clock.add(Phase::Present, Duration::from_nanos(999));
        assert_eq!(
            clock.phases().present,
            PhaseTime::Micros(0),
            "a step that ran under a microsecond ran"
        );
    }
}
