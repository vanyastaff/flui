//! The frame-time trend of ADR-0396 §4: tonight's frame times of a scenario judged against
//! the same scenario's runs on the same platform.
//!
//! A record is one scenario's [`PerfReport`] on one run, as `perf.stop` answered it, with the
//! run's number, platform and commit beside it. Its 90th-percentile frame time is judged
//! against the 95th percentile, by nearest rank, of the 90th percentiles of the scenario's last
//! [`HISTORY_RUNS`] earlier runs on that platform. A shared runner's frame times move from run
//! to run, which is why the limit is the platform's own history and not a number in a file,
//! and why the verdict warns and never fails.

use flui_protocol::perf::PerfReport;
use serde::{Deserialize, Serialize};

/// How many earlier runs of a scenario the limit is taken from.
pub(crate) const HISTORY_RUNS: usize = 30;

/// Fewer earlier runs than this leave tonight's record unjudged. The nearest-rank 95th
/// percentile of fewer than 20 runs is their largest, so one slow night would set the limit;
/// from 20 runs on it is at most the second largest.
pub(crate) const MIN_HISTORY_RUNS: usize = 20;

/// One scenario's frame times on one run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FrameTimes {
    /// The run's number, which grows with each run of the workflow: what orders the history.
    pub(crate) run: u64,
    /// Where it ran (`windows`, `macos`, `linux-x11`): a limit is a platform's own.
    pub(crate) platform: String,
    /// The commit the run built.
    pub(crate) commit: String,
    /// The scenario, named as its perf baseline file is (`app_scroll_notes`).
    pub(crate) scenario: String,
    /// What `perf.stop` answered for the scenario's span.
    pub(crate) report: PerfReport,
}

/// What tonight's record is, against its history.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Verdict {
    /// The span presented no frame, so its percentiles are zero and say nothing.
    NoFrames,
    /// Fewer than [`MIN_HISTORY_RUNS`] earlier runs: the record joins the history unjudged.
    Recorded {
        /// The earlier runs there are.
        runs: usize,
    },
    /// The 90th percentile is at or under the limit.
    Within {
        /// The limit, in milliseconds.
        limit_ms: f64,
        /// The earlier runs the limit was taken from.
        runs: usize,
    },
    /// The 90th percentile is over the limit.
    Slower {
        /// The limit, in milliseconds.
        limit_ms: f64,
        /// The earlier runs the limit was taken from.
        runs: usize,
    },
}

/// Judges `tonight` against the records of `history` that share its platform and scenario
/// and come from an earlier run. A run that recorded the scenario twice counts once, with the
/// first of its records; a record with no frame is left out. Every time a record holds is finite:
/// JSON has no non-finite number, so a records file that held one does not parse.
pub(crate) fn judge(tonight: &FrameTimes, history: &[FrameTimes]) -> Verdict {
    let p90 = tonight.report.frame_time.p90;
    if tonight.report.frames == 0 {
        return Verdict::NoFrames;
    }
    let mut earlier: Vec<&FrameTimes> = history
        .iter()
        .filter(|record| {
            record.platform == tonight.platform
                && record.scenario == tonight.scenario
                && record.run < tonight.run
                && record.report.frames > 0
        })
        .collect();
    // Newest first; the sort is stable, so a run's first record stays first for the dedup.
    earlier.sort_by_key(|record| std::cmp::Reverse(record.run));
    earlier.dedup_by_key(|record| record.run);
    earlier.truncate(HISTORY_RUNS);
    let runs = earlier.len();
    if runs < MIN_HISTORY_RUNS {
        return Verdict::Recorded { runs };
    }
    let mut p90s: Vec<f64> = earlier
        .iter()
        .map(|record| record.report.frame_time.p90)
        .collect();
    p90s.sort_by(f64::total_cmp);
    // Nearest rank: the smallest value with at least 95% of the runs at or under it. `runs`
    // is at least `MIN_HISTORY_RUNS`, so the rank is at least 1.
    let rank = (95 * runs).div_ceil(100);
    let limit_ms = p90s[rank - 1];
    if p90 > limit_ms {
        Verdict::Slower { limit_ms, runs }
    } else {
        Verdict::Within { limit_ms, runs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_protocol::perf::Distribution;

    fn record(run: u64, scenario: &str, frames: u64, p90: f64) -> FrameTimes {
        let mut report = PerfReport::default();
        report.frames = frames;
        report.frame_time = Distribution::new(p90 / 2.0, p90, p90, p90, p90);
        FrameTimes {
            run,
            platform: "linux-x11".to_owned(),
            commit: "abc".to_owned(),
            scenario: scenario.to_owned(),
            report,
        }
    }

    /// Runs `1..=runs` of `app_start`, each with a 90th percentile of 5 ms.
    fn steady(runs: u64) -> Vec<FrameTimes> {
        (1..=runs)
            .map(|run| record(run, "app_start", 60, 5.0))
            .collect()
    }

    #[test]
    fn the_limit_is_the_nearest_rank_95th_percentile_of_the_earlier_runs() {
        // Twenty earlier runs whose 90th percentiles are 1..=20 ms, in no order.
        let history: Vec<FrameTimes> = (1..=20_u32)
            .map(|run| {
                record(
                    u64::from(run),
                    "app_scroll_notes",
                    60,
                    f64::from((run * 7) % 20 + 1),
                )
            })
            .collect();
        // 95% of 20 runs is 19: the 19th smallest of 1..=20 is 19.
        assert_eq!(
            judge(&record(21, "app_scroll_notes", 60, 19.0), &history),
            Verdict::Within {
                limit_ms: 19.0,
                runs: 20
            }
        );
        assert_eq!(
            judge(&record(21, "app_scroll_notes", 60, 19.5), &history),
            Verdict::Slower {
                limit_ms: 19.0,
                runs: 20
            }
        );
        // 95% of 30 runs is 28.5, rounded up to the 29th smallest of 1..=30.
        let history: Vec<FrameTimes> = (1..=30_u32)
            .map(|run| record(u64::from(run), "app_scroll_notes", 60, f64::from(run)))
            .collect();
        assert_eq!(
            judge(&record(31, "app_scroll_notes", 60, 28.5), &history),
            Verdict::Within {
                limit_ms: 29.0,
                runs: 30
            }
        );
    }

    #[test]
    fn only_the_last_thirty_earlier_runs_count() {
        // Forty runs: the ten oldest are slow and fall out of the window.
        let history: Vec<FrameTimes> = (1..=40_u64)
            .map(|run| record(run, "app_start", 60, if run <= 10 { 100.0 } else { 5.0 }))
            .collect();
        assert_eq!(
            judge(&record(41, "app_start", 60, 6.0), &history),
            Verdict::Slower {
                limit_ms: 5.0,
                runs: 30
            }
        );
    }

    #[test]
    fn records_of_another_platform_scenario_or_run_or_without_frames_do_not_count() {
        let mut history = steady(20);
        // One frame is a frame: the run counts.
        history[0].report.frames = 1;
        let mut other_platform = record(21, "app_start", 60, 100.0);
        other_platform.platform = "windows".to_owned();
        history.push(other_platform);
        history.push(record(22, "app_open_note", 60, 100.0));
        history.push(record(23, "app_start", 0, 100.0));
        // Tonight's own run and a later one.
        history.push(record(30, "app_start", 60, 100.0));
        history.push(record(31, "app_start", 60, 100.0));
        // Any of them counted would make the earlier runs 21.
        assert_eq!(
            judge(&record(30, "app_start", 60, 6.0), &history),
            Verdict::Slower {
                limit_ms: 5.0,
                runs: 20
            }
        );
    }

    #[test]
    fn a_short_history_records_without_judging() {
        assert_eq!(
            judge(&record(20, "app_start", 60, 500.0), &steady(19)),
            Verdict::Recorded { runs: 19 }
        );
    }

    #[test]
    fn a_run_recorded_twice_counts_once_with_its_first_record() {
        let mut history = steady(20);
        history.insert(0, record(20, "app_start", 60, 50.0));
        history.insert(0, record(19, "app_start", 60, 50.0));
        // Twenty runs, two of them at 50 ms: the 19th smallest is 50. Their later records at
        // 5 ms would give 5, and counting both records of each would give 22 runs.
        assert_eq!(
            judge(&record(21, "app_start", 60, 40.0), &history),
            Verdict::Within {
                limit_ms: 50.0,
                runs: 20
            }
        );
    }

    #[test]
    fn tonight_without_frames_is_not_judged() {
        let history = steady(20);
        assert_eq!(
            judge(&record(21, "app_start", 0, 0.0), &history),
            Verdict::NoFrames
        );
    }
}
