//! What an application keeps of a way it has gone and come back from.
//!
//! A screen that is opened and closed leaves behind what is kept for the next time, and that is kept
//! once. So a way that leads back to the state it began in is gone again and again, the heap is read
//! after each round (`app.memory`), and what still grows by about the same each time is kept by nothing
//! the window shows.
//!
//! How many rounds that takes is up to the app. Its caches fill in bursts: a page whose transition draws
//! its texts at sizes never drawn before grew the heap by 100 to 500 KB in most of the first fifteen
//! rounds, and by nothing after. A fixed number of rounds would take that for a leak, or miss one of
//! 10 KB a round under it. So the rounds go on until the last [`WINDOW`] of them agree, and a leak is one
//! where the [`WINDOW`] before those agreed too.
//!
//! What is lost in few and large pieces is not seen: a list of plain bytes that is never emptied grows
//! once in many rounds, when its room doubles. Nor is less than [`LEAST`] a round, which an app
//! that leaks nothing may grow by.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Instant;

use flui_protocol::app::HeapReading;
use flui_protocol::arguments::ArgumentValues;
use flui_protocol::method::{AppMemory, Method as _};

use super::run::{Came, READS, RunningApp, interrupted};
use super::step::Step;
use super::violation::{self, StepRefusal, Violation};
use crate::error::Result;

/// How often a round is gone before the heap is first read: what is kept for the next time is kept then.
const WARM_UP: usize = 2;

/// How many rounds have to agree.
const WINDOW: usize = 8;

/// What an app that leaks nothing holds more or less of from one round to the next, in bytes.
const MOVES: i64 = 12 * 1024;

/// The least a leak is, in bytes a round: more than an app that leaks nothing grows by.
const LEAST: i64 = 4096;

/// How often a round is gone at most. An app still in bursts by then is answered as [`Growth::Unsettled`].
const MOST: usize = 48;

/// How the heap went on over the rounds of a [`RepeatedLoop`] way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Growth {
    /// It came to rest: a round leaves less than 4 KiB behind, which an app that leaks nothing does too.
    Settled,
    /// It grew by about this much each round, and had not stopped.
    Steady {
        /// The bytes a round left behind, the rounds of a burst aside.
        bytes_per_round: u64,
    },
    /// The rounds were over before it was told: it grew by much in some and by nothing in others, as a
    /// cache that fills does, or there were too few.
    Unsettled,
}

/// A way that led back to where it began, gone again and again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct RepeatedLoop {
    /// The steps to where the round begins, from what the app opens on.
    pub way: Vec<Step>,
    /// The steps of a round.
    pub round: Vec<Step>,
    /// The bytes on the app's heap before the first round that counts, and after each.
    pub heap: Vec<u64>,
    /// How it went on.
    pub growth: Growth,
}

impl RepeatedLoop {
    /// The bytes that stay on the heap each time, where the way leaves some behind.
    #[must_use]
    pub const fn keeps(&self) -> Option<u64> {
        match self.growth {
            Growth::Steady { bytes_per_round } => Some(bytes_per_round),
            Growth::Settled | Growth::Unsettled => None,
        }
    }
}

/// `about 9.8 KiB stay each time: tap button "Open", then tap button "Back"`.
impl fmt::Display for RepeatedLoop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.growth {
            Growth::Steady { bytes_per_round } => {
                #[expect(clippy::cast_precision_loss, reason = "shown to a tenth")]
                let kib = bytes_per_round as f64 / 1024.0;
                write!(f, "about {kib:.1} KiB stay each time")?;
            }
            Growth::Settled => write!(f, "less than 4 KiB stay each time")?,
            Growth::Unsettled => write!(
                f,
                "not told in {} rounds",
                self.heap.len().saturating_sub(1)
            )?,
        }
        for (at, step) in self.round.iter().enumerate() {
            write!(f, "{}{step}", if at == 0 { ": " } else { ", then " })?;
        }
        Ok(())
    }
}

/// What going a round came to.
pub(super) enum Went {
    /// The heap after each round that counts; the app is where the round begins.
    Round(Vec<u64>),
    /// It led elsewhere, or could not be gone, and the app is wherever that led.
    Astray,
    /// Something is wrong after the last step.
    Wrong(Violation),
    /// The app does not say what its heap holds, for this reason.
    Unread(String),
}

/// What was done in a run of the app since it opened.
#[derive(Default)]
pub(super) struct Path {
    pub(super) steps: Vec<Step>,
    /// The places in it of those that found nothing to be done on.
    pub(super) idle: Vec<usize>,
    /// What those with arguments gave, by their places in it.
    pub(super) given: BTreeMap<usize, ArgumentValues>,
}

/// Take `steps` one by one, the app waited for after each, and note each in `path`. What came in place of
/// the first that was not taken; none where all were.
pub(super) fn take_all(
    run: &mut RunningApp<'_, '_>,
    steps: &[Step],
    path: &mut Path,
) -> Result<Option<Came>> {
    for step in steps {
        path.steps.push(step.clone());
        let came = run.take(step, true)?;
        let at = path.steps.len() - 1;
        let values = run.take_values();
        if !values.is_empty() {
            path.given.insert(at, values);
        }
        if matches!(came, Came::Barred | Came::Missed(_) | Came::Refused) {
            path.idle.push(at);
        }
        match came {
            Came::Taken { .. } => {}
            other => return Ok(Some(other)),
        }
    }
    Ok(None)
}

/// Go the round of `steps` until what the heap does is told, or until `until`. `is_back` says whether the
/// app is where the round began, and `gone` hears of each round.
pub(super) fn go(
    run: &mut RunningApp<'_, '_>,
    steps: &[Step],
    path: &mut Path,
    until: Instant,
    is_back: impl Fn(&RunningApp<'_, '_>) -> bool,
    mut gone: impl FnMut(),
) -> Result<Went> {
    let mut heap = Vec::new();
    for round in 0..WARM_UP + MOST {
        if Instant::now() >= until {
            break;
        }
        match take_all(run, steps, path)? {
            None if is_back(run) => {}
            Some(Came::Wrong(violation) | Came::Missed(Some(violation))) => {
                return Ok(Went::Wrong(violation));
            }
            _ => return Ok(Went::Astray),
        }
        gone();
        if round + 1 < WARM_UP {
            continue;
        }
        match read_heap(run)? {
            Heap::Bytes(bytes) => heap.push(bytes),
            Heap::Unread(why) => return Ok(Went::Unread(why)),
            Heap::Wrong(violation) => return Ok(Went::Wrong(violation)),
            Heap::Left => return Ok(Went::Astray),
        }
        if growth_of(&heap) != Growth::Unsettled {
            break;
        }
    }
    Ok(Went::Round(heap))
}

/// What came of asking an app what its heap holds.
pub(super) enum Heap {
    Bytes(u64),
    /// It does not say, for this reason.
    Unread(String),
    /// It went wrong since the last step: it ended, or answers no more.
    Wrong(Violation),
    /// It left as an app does.
    Left,
}

/// Ask the app what its heap holds, again where it is busy.
pub(super) fn read_heap(run: &mut RunningApp<'_, '_>) -> Result<Heap> {
    if !run.driver().serves(AppMemory::NAME) {
        return Ok(Heap::Unread(
            "this app's agent does not answer `app.memory`".to_owned(),
        ));
    }
    let mut reads = 1;
    loop {
        let answer = run.driver().app_memory();
        if run.driver().is_interrupted() {
            return Err(interrupted());
        }
        let error = match answer {
            Ok(memory) => {
                return Ok(match memory.heap {
                    HeapReading::InUse { bytes } => Heap::Bytes(bytes),
                    HeapReading::NotMeasured { reason } => Heap::Unread(reason),
                    _ => {
                        Heap::Unread("the app answers in a form this tool does not know".to_owned())
                    }
                });
            }
            Err(error) => error,
        };
        match violation::refused(error, run.driver()) {
            StepRefusal::Wrong(violation) => return Ok(Heap::Wrong(violation)),
            StepRefusal::Late(message) => {
                return Ok(Heap::Wrong(Violation::Unresponsive { message }));
            }
            StepRefusal::Left | StepRefusal::Missed | StepRefusal::FellThrough => {
                return Ok(Heap::Left);
            }
            StepRefusal::Busy(_) if reads < READS => reads += 1,
            StepRefusal::Busy(error) | StepRefusal::Broke(error) => return Err(error),
        }
    }
}

/// How a heap went on that held `heap` after each round.
pub(super) fn growth_of(heap: &[u64]) -> Growth {
    let grown: Vec<i64> = (heap.windows(2))
        .map(|two| two[1].cast_signed().wrapping_sub(two[0].cast_signed()))
        .collect();
    let (before, Some(last)) = last_window(&grown) else {
        return Growth::Unsettled;
    };
    let before = last_window(before).1.map(Typical::of);
    let last = Typical::of(last);
    if last.grown < LEAST {
        // What stays only every few rounds is outside the middle half, and a cache fills in bursts too: one
        // that still grows on the whole is waited for until it was quiet for as long before.
        let is_quiet = last.whole < LEAST
            || before.is_some_and(|before| before.grown < LEAST && before.whole < LEAST);
        return if is_quiet {
            Growth::Settled
        } else {
            Growth::Unsettled
        };
    }
    let Some(before) = before else {
        return Growth::Unsettled;
    };
    let (less, more) = (last.grown.min(before.grown), last.grown.max(before.grown));
    if last.is_steady && before.is_steady && less >= LEAST && more / 2 <= less {
        Growth::Steady {
            bytes_per_round: i64::midpoint(less, more).unsigned_abs(),
        }
    } else {
        Growth::Unsettled
    }
}

/// The last [`WINDOW`] of `rounds`, and those before it.
const fn last_window(rounds: &[i64]) -> (&[i64], Option<&[i64; WINDOW]>) {
    match rounds.split_last_chunk() {
        Some((before, last)) => (before, Some(last)),
        None => (rounds, None),
    }
}

/// What the rounds of a [`WINDOW`] have in common.
struct Typical {
    /// The mean of the middle half of them. A burst of a cache is among the rest, and what one round
    /// holds until the next gives it back evens out.
    grown: i64,
    /// The mean of all of them.
    whole: i64,
    /// Whether that half lies near its mean.
    is_steady: bool,
}

impl Typical {
    fn of(rounds: &[i64; WINDOW]) -> Self {
        let mut sorted = *rounds;
        sorted.sort_unstable();
        let middle = &sorted[WINDOW / 4..WINDOW - WINDOW / 4];
        let mean = |of: &[i64]| {
            let sum: i128 = of.iter().copied().map(i128::from).sum();
            i64::try_from(sum / of.len() as i128).unwrap_or(i64::MAX)
        };
        let grown = mean(middle);
        // A mean lies between what it is of.
        let near = (grown / 2).max(MOVES).unsigned_abs();
        Self {
            grown,
            whole: mean(&sorted),
            is_steady: middle.iter().all(|round| round.abs_diff(grown) <= near),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Growth, growth_of};

    /// Recorded of an inbox whose message is opened and closed (llvmpipe, 2026-12-29), as the system counts
    /// the heap of the whole process, the graphics driver included: harder to judge than what the driver
    /// reads. What
    /// each round left there, with nothing leaked, and with 10,000 bytes leaked by each opening.
    const CACHES: [i64; 32] = [
        49_696, 304_256, 416_720, 82_624, 85_824, 429_360, 1_264, 1_488, 5_184, 16_560, -10_064,
        165_920, 3_840, 1_104, 4_016, 400, -1_184, 2_992, -3_360, 3_616, 736, 1_936, 1_984, -2_048,
        5_968, 672, -2_128, 1_376, 8_976, 240, -656, 175_856,
    ];
    const LEAKS: [i64; 32] = [
        58_576, 233_408, 271_632, 12_544, 95_424, 520_976, 7_472, 13_088, 13_424, 15_488, 241_184,
        179_280, 13_072, 7_584, 9_728, 11_696, 12_768, 83_376, 13_376, 7_344, 26_128, 2_656,
        10_256, 7_600, 17_808, 10_688, 12_736, 11_008, 13_120, 12_784, 10_992, 12_240,
    ];

    /// The same, gone the other way about by taps, with nothing leaked.
    const BURSTS: [i64; 15] = [
        456_400, 309_840, 371_168, 548_176, 155_904, 42_496, 569_840, 3_360, 20_080, 80_256,
        138_800, -880, 99_232, 3_392, 1_120,
    ];
    /// A dialog of it, with 3,000 bytes leaked by each of the two builds, on the average, that opening and
    /// closing it takes.
    const SMALL_LEAKS: [i64; 48] = [
        43_440, 9_696, 13_680, 20_688, 1_856, 13_984, 14_224, -2_272, 98_288, 10_896, -720, 11_808,
        10_416, 960, 14_352, 5_632, -112, 13_616, 18_208, 178_448, -2_256, 11_104, 10_096, -1_776,
        14_000, 11_136, -2_912, 9_856, 9_568, -3_824, 13_104, 10_816, -3_200, 12_272, 10_496,
        9_360, -1_824, 11_760, 10_944, -1_760, 22_592, 10_816, -1_920, 9_424, 11_680, -3_600,
        10_128, 11_744,
    ];

    /// The same application as `flui check` reads it, by the count of its own allocator: the ways of three
    /// runs with nothing leaked.
    const COUNTED: [&[i64]; 7] = [
        &[
            29_436, -6_801, 46_676, -53_622, -7_988, 4_342, 4_508, -8_178,
        ],
        &[28_108, -6_370, 46_300, 6_134, -66_944, 4_238, 5_348, -7_962],
        &[
            26_996, -7_370, 47_708, 4_262, -7_172, -54_102, 3_364, -7_458,
        ],
        &[
            4_121, 8_833, 4_927, -4_881, 5_183, -7_677, 4_735, 15_380, 3_260, -14_577,
        ],
        &[-6_559, 15_980, -7_135, 7_022, 2_864, 6_441, 5_040, -13_233],
        &[786, -4_364, 619, 1_481, 3_009, 2_065, 4_318, -11_863],
        &[
            266_035, -19_628, 228_562, 265_063, 17_484, 166_681, 2_649, 421_370, 20_357, 3_246,
            -25_072, 17_441, 6_756, 5_038, -7_208, -13_881,
        ],
    ];
    /// Its message in the third run: quiet for the most part, while a cache still took 447 KB in one of the
    /// last eight rounds.
    const COUNTED_IN_A_BURST: [i64; 14] = [
        258_065, 10_032, 231_021, 255_100, 11_263, 152_294, -10_507, 447_053, -8_085, 14_242,
        15_434, -5_510, 432, -14_710,
    ];
    /// Its dialog with 3,000 and with 10,000 bytes leaked by each of the two builds a round takes, and its
    /// message with 10,000 leaked by the one.
    const COUNTED_LEAKS: [(&[i64], u64); 3] = [
        (
            &[
                37_500, -362, 53_484, 10_430, -60_448, 11_190, 10_420, -2_394, 95_308, 9_078, 524,
                9_654, 9_980, -1_890, 11_220, 9_478,
            ],
            8_733,
        ),
        (
            &[
                47_324, 13_527, 67_484, -33_254, 12_036, 24_318, 24_212, 12_462, 109_172, 24_086,
                13_852, 24_366, 24_036, 11_782, 25_212, 24_086,
            ],
            21_386,
        ),
        (
            &[
                301_159, 145_542, 7_283, 228_926, 279_027, 6_701, 636, 39_887, 432_331, 19_131,
                5_149, 8_345, 10_649, 22_095, 9_915, 2_143, 15_109, 9_833, 15_251, 7_938, 11_655,
            ],
            11_417,
        ),
    ];

    fn heap(grown: &[i64]) -> Vec<u64> {
        let mut heap = vec![133_200_368_u64];
        heap.extend(grown.iter().scan(heap[0], |held, by| {
            *held = held.saturating_add_signed(*by);
            Some(*held)
        }));
        heap
    }

    /// The first answer other than that nothing is told yet, and after how many rounds.
    fn told(grown: &[i64]) -> (usize, Growth) {
        let heap = heap(grown);
        let growth = |rounds: &usize| growth_of(&heap[..=*rounds]);
        let rounds = (0..=grown.len()).find(|rounds| growth(rounds) != Growth::Unsettled);
        let rounds = rounds.expect("it is told in the end");
        (rounds, growth(&rounds))
    }

    #[test]
    fn what_an_application_counts_of_itself_is_told_by_the_end() {
        for grown in COUNTED {
            assert_eq!(told(grown), (grown.len(), Growth::Settled), "{grown:?}");
        }
        assert_eq!(growth_of(&heap(&COUNTED_IN_A_BURST)), Growth::Unsettled);
        for (grown, bytes_per_round) in COUNTED_LEAKS {
            let growth = Growth::Steady { bytes_per_round };
            assert_eq!(told(grown), (grown.len(), growth), "{grown:?}");
        }
    }

    #[test]
    fn caches_that_fill_are_no_leak() {
        let (rounds, growth) = told(&CACHES);
        assert_eq!(growth, Growth::Settled);
        assert!((9..=24).contains(&rounds), "told after {rounds}");
        for grown in [&CACHES[..], &BURSTS] {
            // Whichever round the counting begins and ends with.
            for from in 0..grown.len() - 8 {
                for to in from + 8..=grown.len() {
                    let growth = growth_of(&heap(&grown[from..to]));
                    assert!(
                        !matches!(growth, Growth::Steady { .. }),
                        "{from}..{to}: {growth:?}"
                    );
                }
            }
        }
    }

    /// Whichever round the counting begins with, a leak is never taken for a heap that came to rest.
    #[test]
    fn a_leak_is_seen_once_the_caches_are_full() {
        for (grown, least, most) in [(&LEAKS[..], 9_000, 16_000), (&SMALL_LEAKS, 4_500, 12_000)] {
            for from in 0..grown.len() - 24 {
                let (rounds, growth) = told(&grown[from..]);
                let Growth::Steady { bytes_per_round } = growth else {
                    panic!("from {from}, told after {rounds}: {growth:?}");
                };
                assert!(
                    (least..=most).contains(&bytes_per_round),
                    "from {from}: {bytes_per_round}"
                );
            }
        }
    }

    /// An app whose heap does not move otherwise is told at once, and a leak once it was seen twice over.
    #[test]
    fn a_still_heap_is_told_in_the_fewest_rounds() {
        assert_eq!(told(&[0; 8]), (8, Growth::Settled));
        let steady = |bytes_per_round| Growth::Steady { bytes_per_round };
        assert_eq!(told(&[4096; 16]), (16, steady(4096)));
        assert_eq!(told(&[4095; 16]), (8, Growth::Settled));
        assert_eq!(growth_of(&[]), Growth::Unsettled);
        assert_eq!(growth_of(&heap(&[1 << 20; 7])), Growth::Unsettled);
    }

    /// What stays only every few rounds is no less of a leak, and is never told as a heap at rest.
    #[test]
    fn what_stays_every_few_rounds_is_not_at_rest() {
        for every in 2..=5 {
            // 10,000 bytes a round on the whole.
            let grown: Vec<i64> = (0..48)
                .map(|round| {
                    if round % every == 0 {
                        10_000 * every
                    } else {
                        0
                    }
                })
                .collect();
            for from in 0..5 {
                for to in from + 1..=48 {
                    let growth = growth_of(&heap(&grown[from..to]));
                    assert_ne!(growth, Growth::Settled, "every {every}: {from}..{to}");
                }
            }
        }
    }

    /// A heap that is given back was no leak.
    #[test]
    fn a_heap_that_shrinks_is_settled() {
        assert_eq!(told(&[-50_000; 8]), (8, Growth::Settled));
    }
}
