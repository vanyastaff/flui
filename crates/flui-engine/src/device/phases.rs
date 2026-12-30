//! A frame's phase clock (ADR-0459 §2): when each step of one frame ran on
//! the CPU, and the `info` spans on `flui.raster` that mark the same steps for
//! a subscriber.
//!
//! The clock belongs to one draw of one slot: [`crate::GpuContext`] makes one
//! for each draw, so a lent frame's steps, or a frame drawn while another was
//! not shown, never reach the report of the frame after it. A step the
//! frame's path never runs stays [`PhaseTime::NotRun`].

use std::time::Duration;

use flui_foundation::{PhaseTime, RasterPhases, RasterStep, StepSpan};
use smallvec::SmallVec;
use web_time::Instant;

/// An `info` span on `flui.raster` for `step`, entered by the code that runs
/// it: a release build keeps it (`release-max-level-info`), and a subscriber
/// that does not enable the target pays the callsite's cached interest check.
pub(crate) fn trace_span(step: RasterStep) -> tracing::Span {
    match step {
        RasterStep::Plan => tracing::info_span!(target: "flui.raster", "plan"),
        RasterStep::Record => tracing::info_span!(target: "flui.raster", "record"),
        RasterStep::Lower => tracing::info_span!(target: "flui.raster", "lower"),
        RasterStep::Replay => tracing::info_span!(target: "flui.raster", "replay"),
        RasterStep::Blit => tracing::info_span!(target: "flui.raster", "blit"),
        RasterStep::Overlay => tracing::info_span!(target: "flui.raster", "overlay"),
        RasterStep::Submit => tracing::info_span!(target: "flui.raster", "submit"),
        RasterStep::Present => tracing::info_span!(target: "flui.raster", "present"),
        _ => tracing::info_span!(target: "flui.raster", "step"),
    }
}

/// The spans of one draw, in the order they were run: a window frame has ten,
/// and one encoded again after a suboptimal present as many again.
#[derive(Debug, Default)]
pub(crate) struct PhaseClock {
    spans: SmallVec<[StepSpan; 20]>,
}

impl PhaseClock {
    /// `step` ran from `began` to now.
    pub(crate) fn since(&mut self, step: RasterStep, began: Instant) {
        self.add(StepSpan::new(step, began, began.elapsed()));
    }

    fn add(&mut self, span: StepSpan) {
        self.spans.push(span);
    }

    /// When each step ran.
    pub(crate) fn spans(&self) -> &[StepSpan] {
        &self.spans
    }

    /// The steps in whole microseconds, each rounded down, so they never add
    /// up to more than the time they were measured in.
    pub(crate) fn phases(&self) -> RasterPhases {
        let time = |step: RasterStep| {
            let mut spans = self.spans.iter().filter(|span| span.step == step);
            let first = spans.next().map(|span| span.spent);
            first.map_or(PhaseTime::NotRun, |first| {
                let spent = spans.fold(first, |sum, span| sum.saturating_add(span.spent));
                PhaseTime::Micros(u64::try_from(spent.as_micros()).unwrap_or(u64::MAX))
            })
        };
        let mut phases = RasterPhases::default();
        phases.plan = time(RasterStep::Plan);
        phases.record = time(RasterStep::Record);
        phases.lower = time(RasterStep::Lower);
        phases.replay = time(RasterStep::Replay);
        phases.blit = time(RasterStep::Blit);
        phases.overlay = time(RasterStep::Overlay);
        phases.submit = time(RasterStep::Submit);
        phases.present = time(RasterStep::Present);
        phases
    }
}

/// When a frame's content step recorded and lowered, measured where the
/// painter runs them; the rest of the content step is its replay.
#[derive(Debug, Default, Clone)]
pub(crate) struct ContentPhases {
    inner: SmallVec<[StepSpan; 2]>,
}

impl ContentPhases {
    /// `step`, a part of the content step, ran from `began` to now.
    pub(crate) fn since(&mut self, step: RasterStep, began: Instant) {
        self.inner.push(StepSpan::new(step, began, began.elapsed()));
    }

    /// Adds a content step that ran for `spent` from `began` to `clock`: the
    /// parts measured inside it, and what is between them as its replay.
    /// Leaves the record empty.
    pub(crate) fn settle_into(&mut self, clock: &mut PhaseClock, began: Instant, spent: Duration) {
        let mut at = Duration::ZERO;
        let replay = |from: Duration, to: Duration, clock: &mut PhaseClock| {
            clock.add(StepSpan::new(
                RasterStep::Replay,
                began + from,
                to.saturating_sub(from),
            ));
        };
        for part in self.inner.drain(..) {
            let from = part.began.saturating_duration_since(began).clamp(at, spent);
            let to = from.saturating_add(part.spent).min(spent);
            if from > at {
                replay(at, from, clock);
            }
            clock.add(StepSpan::new(
                part.step,
                began + from,
                to.saturating_sub(from),
            ));
            at = to;
        }
        replay(at, spent, clock);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use flui_foundation::{PhaseTime, RasterStep, StepSpan};
    use web_time::Instant;

    use super::{ContentPhases, PhaseClock};

    const fn us(micros: u64) -> Duration {
        Duration::from_micros(micros)
    }

    /// The spans of a content step of 1000 µs with `parts` measured inside it, each from its start for
    /// its time.
    fn settled(parts: &[(RasterStep, u64, u64)]) -> (PhaseClock, Vec<(RasterStep, u128, u128)>) {
        let began = Instant::now();
        let mut content = ContentPhases::default();
        for &(step, from, spent) in parts {
            content
                .inner
                .push(StepSpan::new(step, began + us(from), us(spent)));
        }
        let mut clock = PhaseClock::default();
        content.settle_into(&mut clock, began, us(1_000));
        let spans = clock.spans().iter().map(|span| {
            let from = span.began.duration_since(began);
            (span.step, from.as_micros(), span.spent.as_micros())
        });
        let spans = spans.collect();
        (clock, spans)
    }

    /// A content step splits into its recording, its lowering and the rest as replay, none over another
    /// and none past the step's own time, and the steps it did not run stay not run.
    ///
    /// Red-check: leave out the replay before a part in `ContentPhases::settle_into`.
    /// ```diff
    /// src/device/phases.rs
    /// -            if from > at {
    /// -                replay(at, from, clock);
    /// -            }
    /// ```
    #[test]
    fn a_content_step_splits_into_record_lower_and_replay() {
        let (clock, spans) =
            settled(&[(RasterStep::Record, 0, 300), (RasterStep::Lower, 400, 200)]);
        let expected = [
            (RasterStep::Record, 0, 300),
            (RasterStep::Replay, 300, 100),
            (RasterStep::Lower, 400, 200),
            (RasterStep::Replay, 600, 400),
        ];
        assert_eq!(spans, expected);
        let phases = clock.phases();
        assert_eq!(phases.record, PhaseTime::Micros(300));
        assert_eq!(phases.lower, PhaseTime::Micros(200));
        assert_eq!(phases.replay, PhaseTime::Micros(500));
        assert_eq!(phases.plan, PhaseTime::NotRun);
        assert_eq!(phases.blit, PhaseTime::NotRun);
        assert_eq!(phases.present, PhaseTime::NotRun);

        // Measured apart, the parts may round over each other and past the step: they are clamped to it.
        let (clock, _) = settled(&[(RasterStep::Record, 0, 900), (RasterStep::Lower, 850, 900)]);
        assert_eq!(clock.phases().total_micros(), 1_000);
    }

    /// A step that ran under a microsecond ran.
    #[test]
    fn a_step_under_a_microsecond_is_no_step_that_did_not_run() {
        let mut clock = PhaseClock::default();
        let spent = Duration::from_nanos(999);
        clock.add(StepSpan::new(RasterStep::Present, Instant::now(), spent));
        assert_eq!(clock.phases().present, PhaseTime::Micros(0));
    }
}
