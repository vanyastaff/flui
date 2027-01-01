//! Where a run goes from its last sampled position on.

use std::time::Duration;

use super::motion::run_velocity;
use super::run::SimulationRun;
use super::sample::{SampleIdentity, SampleTime};
use super::{AnimationController, Opaque, Retirement, Simulation, TickSource};

/// Where a run stands at a moment ahead, and how fast it goes there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSample {
    /// The value the run is to have.
    pub value: f64,
    /// Its velocity there, in value units a second; zero once the run has ended.
    pub velocity: f64,
}

impl AnimationController {
    /// The next `N` positions of the run, `step` apart, the first of them the one the last frame
    /// sampled: what a tick at each of those times would give, without one.
    ///
    /// Past its end the run stands where it ends. `None` where the next positions are not known from
    /// this one: nothing runs or the run is paused, it repeats, its rest waits for the pixels of a
    /// display, its rate is about to change, or a position is not finite. Curves and simulations are
    /// user code and run outside the state borrow; one that replaces the run gives `None` too.
    #[must_use]
    pub fn samples_ahead<const N: usize>(&self, step: Duration) -> Option<[MotionSample; N]> {
        let (source, identity, playback, span, duration, bounds, times) = {
            let inner = self.inner.borrow();
            if inner.run.is_none()
                || inner.playback_rate.is_paused()
                || inner.pending_rate.is_some()
            {
                return None;
            }
            let times: [f64; N] = std::array::from_fn(|index| {
                let after = step.saturating_mul(u32::try_from(index).unwrap_or(u32::MAX));
                let elapsed = inner.last_elapsed.saturating_add(after);
                SampleTime::capture(&inner, elapsed)
                    .local_elapsed
                    .as_secs_f64()
            });
            (
                Opaque::new(inner.tick_source()),
                SampleIdentity {
                    generation: inner.run_generation,
                    epoch: inner.sample_epoch,
                },
                inner.playback_rate.get(),
                inner.target_value - inner.start_value,
                inner.current_duration(),
                (inner.lower_bound, inner.upper_bound),
                times,
            )
        };
        let mut samples = None;
        let mut recovery = Retirement::new();
        recovery.run(|| {
            samples = (|| {
                let mut ended = None;
                let mut samples = [MotionSample {
                    value: 0.0,
                    velocity: 0.0,
                }; N];
                for (sample, cycle) in samples.iter_mut().zip(times) {
                    if let Some(value) = ended {
                        sample.value = value;
                        continue;
                    }
                    let (value, is_done) = position(source.get(), cycle)?;
                    sample.value = value.clamp(bounds.0, bounds.1);
                    if is_done {
                        ended = Some(sample.value);
                    } else {
                        sample.velocity =
                            run_velocity(source.get(), cycle, span, duration, playback);
                    }
                    if !(sample.value.is_finite() && sample.velocity.is_finite()) {
                        return None;
                    }
                }
                Some(samples)
            })();
        });
        recovery.retire(source);
        recovery.finish();
        samples.filter(|_| self.inner.borrow().matches_sample(&identity))
    }
}

/// The value of `source` at `cycle` run-local seconds, and whether the run ends there.
fn position(source: &TickSource, cycle: f64) -> Option<(f64, bool)> {
    match source {
        TickSource::Repeat(_) | TickSource::Simulation(SimulationRun::Value(_)) => None,
        TickSource::Simulation(simulation) => {
            let value = simulation.x(cycle);
            let is_done = simulation.reached_bound(value) || simulation.is_done(cycle);
            Some((value, is_done))
        }
        TickSource::Time {
            curve,
            duration,
            start,
            target,
        } => {
            let progress = if duration.is_zero() {
                1.0
            } else {
                (cycle / duration.as_secs_f64()).clamp(0.0, 1.0)
            };
            Some(if progress <= 0.0 {
                (*start, false)
            } else if progress >= 1.0 {
                (*target, true)
            } else {
                let eased = (curve.as_ref()).map_or(progress, |curve| curve.transform(progress));
                (start + (target - start) * eased, false)
            })
        }
    }
}
