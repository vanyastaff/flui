//! The context's device health: the pacing of its rebuilds after a loss, and
//! the point where a rebuild that keeps failing is given up (ADR-0305 §8,
//! ADR-0267).
//!
//! The executor keeps one [`DeviceRebuilds`] for its context and publishes
//! the [`DeviceHealth`] it derives into the record every slot's owner reads.
//! Time comes from the clock the executor was built with, so a manual clock
//! walks the backoff without sleeping.

use web_time::{Duration, Instant};

use super::DeviceRequestId;

/// Where the context's device stands, as the owner reads it in
/// [`RasterSender::device`](super::RasterSender::device).
///
/// While the device is lost every frame settles
/// [`FrameStatus::DeviceLost`](super::FrameStatus::DeviceLost).
///
/// # Examples
///
/// ```
/// use flui_engine::device::DeviceHealth;
///
/// assert!(!DeviceHealth::Healthy.is_lost());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DeviceHealth {
    /// The device renders.
    #[default]
    Healthy,
    /// The device was lost and the executor rebuilds it on a backoff:
    /// `attempts` rebuilds failed in a row so far, none when the loss was
    /// just seen.
    Rebuilding {
        /// Consecutive failed rebuilds.
        attempts: u32,
    },
    /// The rebuild was given up after `attempts` consecutive failures. The
    /// device stays lost until the owner probes again and sends the device
    /// in a [`RasterCommand::RetryDevice`](super::RasterCommand::RetryDevice).
    GivenUp {
        /// Consecutive failed rebuilds when the rebuild was given up.
        attempts: u32,
    },
}

impl DeviceHealth {
    /// Whether the device is lost: rebuilding or given up.
    #[must_use]
    pub const fn is_lost(self) -> bool {
        match self {
            Self::Healthy => false,
            Self::Rebuilding { .. } | Self::GivenUp { .. } => true,
        }
    }
}

/// The first wait after a failed rebuild: about one frame at 60 Hz.
pub(crate) const REBUILD_BASE: Duration = Duration::from_millis(16);
/// The longest wait between two rebuilds.
pub(crate) const REBUILD_CAP: Duration = Duration::from_secs(1);
/// How many consecutive rebuilds may fail at [`REBUILD_CAP`] before the
/// rebuild is given up. The backoff reaches its ceiling after seven failures,
/// about two seconds after the loss, so ten more give the driver about
/// twelve seconds in all: longer than a Windows driver reset (TDR, two
/// seconds by default) or a GPU switch takes. A driver that hangs every
/// request adds `DEVICE_REQUEST_DEADLINE` to each attempt, about ninety
/// seconds in all.
pub(crate) const REBUILD_ATTEMPTS_AT_CAP: u32 = 10;
/// `REBUILD_BASE << 6` is past the cap, so the shift stops there and never
/// overflows on a long streak.
const SHIFT_CAP: u32 = 6;

/// How long a device request may go unanswered before its attempt fails: a
/// driver that hangs inside the request would otherwise hold the device lost
/// with no attempt counted. Its worker is left to end on its own; the next
/// attempt starts another. Past what a driver takes after a reset (hundreds
/// of milliseconds), short of what a user waits for a frozen window.
pub(crate) const DEVICE_REQUEST_DEADLINE: Duration = Duration::from_secs(5);

/// What one failed rebuild left the streak at, for the executor to log once
/// its state is committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailedRebuild {
    /// The first failure of the streak.
    First,
    /// The first failure with the backoff at its ceiling.
    ReachedCap,
    /// Another failure; the backoff waits `wait`.
    Again { wait: Duration },
    /// The rebuild was given up.
    GivenUp,
}

/// Where the recovery of one context's device stands.
#[derive(Debug, Default)]
pub(crate) enum DeviceRebuilds {
    /// The device renders.
    #[default]
    Healthy,
    /// The device is lost and the executor rebuilds it.
    Rebuilding(Streak),
    /// The rebuild was given up after `attempts` consecutive failures; no
    /// rebuild starts until the device renders again.
    GivenUp {
        /// Consecutive failed rebuilds when the rebuild was given up.
        attempts: u32,
    },
}

/// The consecutive failed rebuilds of a lost device, and what the next one
/// waits for.
#[derive(Debug)]
pub(crate) struct Streak {
    /// Consecutive failed rebuilds.
    attempts: u32,
    /// How many of them failed with the backoff at its ceiling.
    at_cap: u32,
    /// What the next rebuild waits for.
    wait: Pending,
}

impl Streak {
    /// A loss just seen: no rebuild failed yet, and the first is due at once.
    const START: Self = Self {
        attempts: 0,
        at_cap: 0,
        wait: Pending::Now,
    };
}

/// What the next rebuild of a lost device waits for.
#[derive(Debug, Clone, Copy)]
enum Pending {
    /// Nothing: it is due at once.
    Now,
    /// The backoff, which ends at this instant.
    Until(Instant),
    /// The answer to the request started under `ticket` at `started`: no
    /// other request starts meanwhile, and one unanswered past
    /// [`DEVICE_REQUEST_DEADLINE`] fails its attempt.
    Requested {
        ticket: DeviceRequestId,
        started: Instant,
    },
}

impl DeviceRebuilds {
    /// The health this streak publishes.
    pub(crate) fn health(&self) -> DeviceHealth {
        match self {
            Self::Healthy => DeviceHealth::Healthy,
            Self::Rebuilding(streak) => DeviceHealth::Rebuilding {
                attempts: streak.attempts,
            },
            Self::GivenUp { attempts } => DeviceHealth::GivenUp {
                attempts: *attempts,
            },
        }
    }

    /// Consecutive failed rebuilds: none while the device renders.
    fn attempts(&self) -> u32 {
        match self {
            Self::Healthy => 0,
            Self::Rebuilding(streak) => streak.attempts,
            Self::GivenUp { attempts } => *attempts,
        }
    }

    /// When the executor must next turn for the device, for the owner's
    /// wake: `now` while a rebuild is due at once, the request's deadline
    /// while one is under way (its answer wakes the executor sooner), `None`
    /// while the device is healthy or the rebuild is given up.
    pub(crate) fn next_attempt_at(&self, now: Instant) -> Option<Instant> {
        let Self::Rebuilding(streak) = self else {
            return None;
        };
        Some(match streak.wait {
            Pending::Now => now,
            Pending::Until(at) => at,
            Pending::Requested { started, .. } => started
                .checked_add(DEVICE_REQUEST_DEADLINE)
                .unwrap_or(started),
        })
    }

    /// No rebuild can succeed where the executor runs: give up now, until
    /// the owner asks again. The give-up reports the failures counted so
    /// far, none for a device that was healthy, and drops a request under
    /// way.
    pub(crate) fn give_up(&mut self) {
        *self = Self::GivenUp {
            attempts: self.attempts(),
        };
    }

    /// The device was seen lost: a healthy device starts a streak whose
    /// first rebuild is due at once; a streak or a give-up stands.
    pub(crate) fn note_lost(&mut self) {
        if matches!(self, Self::Healthy) {
            *self = Self::Rebuilding(Streak::START);
        }
    }

    /// Whether a rebuild may start at `now`: never while one is under way.
    pub(crate) fn is_due(&self, now: Instant) -> bool {
        let Self::Rebuilding(streak) = self else {
            return false;
        };
        match streak.wait {
            Pending::Now => true,
            Pending::Until(at) => now >= at,
            Pending::Requested { .. } => false,
        }
    }

    /// A request started under `ticket` at `now`; the executor waits for its
    /// answer. Only a streak waits for a request: a healthy or given-up
    /// device records none.
    pub(crate) fn note_requested(&mut self, ticket: DeviceRequestId, now: Instant) {
        if let Self::Rebuilding(streak) = self {
            streak.wait = Pending::Requested {
                ticket,
                started: now,
            };
        }
    }

    /// The request the executor waits for, if one is under way.
    pub(crate) fn requested(&self) -> Option<DeviceRequestId> {
        match self {
            Self::Rebuilding(Streak {
                wait: Pending::Requested { ticket, .. },
                ..
            }) => Some(*ticket),
            Self::Healthy | Self::Rebuilding(_) | Self::GivenUp { .. } => None,
        }
    }

    /// Whether the request under way is unanswered past its deadline at
    /// `now`: the driver hangs, and the attempt fails.
    pub(crate) fn is_request_overdue(&self, now: Instant) -> bool {
        match self {
            Self::Rebuilding(Streak {
                wait: Pending::Requested { started, .. },
                ..
            }) => now.saturating_duration_since(*started) >= DEVICE_REQUEST_DEADLINE,
            Self::Healthy | Self::Rebuilding(_) | Self::GivenUp { .. } => false,
        }
    }

    /// A rebuild failed at `now`: arm the next one, or give the rebuild up
    /// once [`REBUILD_ATTEMPTS_AT_CAP`] failures ran at the ceiling. A
    /// request under way is dropped. A failure on a healthy device starts
    /// its streak, and one after the give-up is counted and stays given up.
    pub(crate) fn record_failure(&mut self, now: Instant) -> FailedRebuild {
        let mut streak = match std::mem::take(self) {
            Self::Healthy => Streak::START,
            Self::Rebuilding(streak) => streak,
            Self::GivenUp { attempts } => {
                *self = Self::GivenUp {
                    attempts: attempts.saturating_add(1),
                };
                return FailedRebuild::GivenUp;
            }
        };
        let shift = streak.attempts.min(SHIFT_CAP);
        let wait = REBUILD_BASE.saturating_mul(1 << shift).min(REBUILD_CAP);
        let first = streak.attempts == 0;
        let at_cap = wait >= REBUILD_CAP;
        let reached_cap = at_cap && streak.at_cap == 0;
        streak.attempts = streak.attempts.saturating_add(1);
        if at_cap {
            streak.at_cap = streak.at_cap.saturating_add(1);
        }
        if streak.at_cap >= REBUILD_ATTEMPTS_AT_CAP {
            *self = Self::GivenUp {
                attempts: streak.attempts,
            };
            return FailedRebuild::GivenUp;
        }
        // A deadline past what an `Instant` holds is no wait at all.
        streak.wait = now.checked_add(wait).map_or(Pending::Now, Pending::Until);
        *self = Self::Rebuilding(streak);
        if first {
            FailedRebuild::First
        } else if reached_cap {
            FailedRebuild::ReachedCap
        } else {
            FailedRebuild::Again { wait }
        }
    }

    /// The device renders again: the streak ends.
    pub(crate) fn recovered(&mut self) {
        *self = Self::Healthy;
    }
}

#[cfg(test)]
mod tests {
    use web_time::Instant;

    use super::{
        DeviceHealth, DeviceRebuilds, FailedRebuild, REBUILD_ATTEMPTS_AT_CAP, REBUILD_BASE,
        REBUILD_CAP,
    };

    // The one engine test that executes on wasm32 as well: the backoff reads
    // `web_time::Instant`, which is `performance.now()` there, and a clock
    // that traps or a deadline that overflows on wasm32 shows up only when a
    // test runs in the wasm VM, not in `cargo check`.
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
    fn the_rebuild_backoff_climbs_to_its_ceiling_and_gives_up_after_ten_at_it() {
        let mut rebuilds = DeviceRebuilds::default();
        let now = Instant::now();
        rebuilds.note_lost();
        assert!(rebuilds.is_due(now), "the first rebuild runs at once");
        assert_eq!(
            rebuilds.next_attempt_at(now),
            Some(now),
            "a rebuild due at once is due now"
        );
        let mut outcomes = Vec::new();
        while outcomes.last() != Some(&FailedRebuild::GivenUp) {
            assert!(outcomes.len() < 100, "the rebuild is given up");
            outcomes.push(rebuilds.record_failure(now));
            if let Some(at) = rebuilds.next_attempt_at(now) {
                assert!(
                    !rebuilds.is_due(now),
                    "the next rebuild waits out the backoff"
                );
                assert!(
                    at.duration_since(now) <= REBUILD_CAP,
                    "never past the ceiling"
                );
                assert!(rebuilds.is_due(at), "the rebuild is due at its deadline");
            }
        }
        // 16, 32, … 512 ms below the ceiling, then ten failures at it.
        let below_cap = 6;
        assert_eq!(outcomes.len(), below_cap + REBUILD_ATTEMPTS_AT_CAP as usize);
        assert_eq!(outcomes[0], FailedRebuild::First);
        assert_eq!(
            outcomes[1],
            FailedRebuild::Again {
                wait: REBUILD_BASE * 2
            }
        );
        assert_eq!(outcomes[below_cap], FailedRebuild::ReachedCap);
        assert_eq!(
            outcomes[below_cap + 1],
            FailedRebuild::Again { wait: REBUILD_CAP },
            "the ceiling is reported once, at the failure that reaches it"
        );
        let failures = u32::try_from(outcomes.len()).expect("a short streak");
        assert_eq!(
            rebuilds.health(),
            DeviceHealth::GivenUp { attempts: failures }
        );
        assert_eq!(
            rebuilds.next_attempt_at(now),
            None,
            "a given-up rebuild needs no wake"
        );
        assert!(!rebuilds.is_due(now + REBUILD_CAP * 100));

        rebuilds.recovered();
        assert_eq!(
            rebuilds.health(),
            DeviceHealth::Healthy,
            "a device adopted after the give-up ends the streak"
        );
    }

    /// One operation of the transition table, applied at the table's `now`.
    #[cfg(not(target_arch = "wasm32"))]
    #[derive(Debug, Clone, Copy)]
    enum Op {
        /// Read the state as it stands.
        Read,
        NoteLost,
        GiveUp,
        Recovered,
        RecordFailure,
        NoteRequested(super::DeviceRequestId),
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row per state and operation reads as a table"
    )]
    fn every_operation_from_every_state_lands_where_the_streak_says() {
        use std::num::NonZeroU64;

        use web_time::Duration;

        use super::{DEVICE_REQUEST_DEADLINE, DeviceRequestId, Pending, Streak};

        struct Row {
            name: &'static str,
            start: DeviceRebuilds,
            op: Op,
            failed: Option<FailedRebuild>,
            health: DeviceHealth,
            next_attempt_at: Option<Instant>,
            due: bool,
            requested: Option<DeviceRequestId>,
            overdue: bool,
        }

        let ticket = |raw: u64| DeviceRequestId::new(NonZeroU64::new(raw).expect("nonzero"));
        let (first_ticket, second_ticket) = (ticket(1), ticket(2));
        let ms = Duration::from_millis;
        // Every start state is stamped at `t0`, and every operation runs at
        // `now`, when a request started at `t0` is overdue.
        let t0 = Instant::now();
        let now = t0 + DEVICE_REQUEST_DEADLINE;
        let streak = |attempts, at_cap, wait| {
            DeviceRebuilds::Rebuilding(Streak {
                attempts,
                at_cap,
                wait,
            })
        };
        let due = || streak(0, 0, Pending::Now);
        let backoff = || streak(2, 0, Pending::Until(now + REBUILD_CAP));
        let requested = || {
            streak(
                1,
                0,
                Pending::Requested {
                    ticket: first_ticket,
                    started: t0,
                },
            )
        };
        let given_up = || DeviceRebuilds::GivenUp { attempts: 16 };
        let healthy = |name, start, op| Row {
            name,
            start,
            op,
            failed: None,
            health: DeviceHealth::Healthy,
            next_attempt_at: None,
            due: false,
            requested: None,
            overdue: false,
        };
        let gave_up = |name, start, op, attempts| Row {
            name,
            start,
            op,
            failed: None,
            health: DeviceHealth::GivenUp { attempts },
            next_attempt_at: None,
            due: false,
            requested: None,
            overdue: false,
        };
        let rebuilding = |name, start, op, attempts, next: Instant, due| Row {
            name,
            start,
            op,
            failed: None,
            health: DeviceHealth::Rebuilding { attempts },
            next_attempt_at: Some(next),
            due,
            requested: None,
            overdue: false,
        };
        let failed = |row: Row, failed| Row {
            failed: Some(failed),
            ..row
        };
        let waiting = |row: Row, ticket, overdue| Row {
            requested: Some(ticket),
            overdue,
            ..row
        };

        let rows = [
            // From healthy.
            healthy("healthy reads healthy", DeviceRebuilds::Healthy, Op::Read),
            rebuilding(
                "a loss starts the streak, due at once",
                DeviceRebuilds::Healthy,
                Op::NoteLost,
                0,
                now,
                true,
            ),
            gave_up(
                "giving up a healthy device loses it with no attempt",
                DeviceRebuilds::Healthy,
                Op::GiveUp,
                0,
            ),
            healthy(
                "recovered while healthy stays healthy",
                DeviceRebuilds::Healthy,
                Op::Recovered,
            ),
            failed(
                rebuilding(
                    "a failure on a healthy device starts its streak",
                    DeviceRebuilds::Healthy,
                    Op::RecordFailure,
                    1,
                    now + REBUILD_BASE,
                    false,
                ),
                FailedRebuild::First,
            ),
            healthy(
                "a healthy device records no request",
                DeviceRebuilds::Healthy,
                Op::NoteRequested(second_ticket),
            ),
            // From rebuilding, due at once.
            rebuilding("a fresh loss is due now", due(), Op::Read, 0, now, true),
            rebuilding(
                "a second loss leaves the streak",
                due(),
                Op::NoteLost,
                0,
                now,
                true,
            ),
            gave_up("giving up a fresh streak", due(), Op::GiveUp, 0),
            healthy("recovered ends a fresh streak", due(), Op::Recovered),
            failed(
                rebuilding(
                    "the first failure waits the base",
                    due(),
                    Op::RecordFailure,
                    1,
                    now + REBUILD_BASE,
                    false,
                ),
                FailedRebuild::First,
            ),
            waiting(
                rebuilding(
                    "a request waits for its deadline",
                    due(),
                    Op::NoteRequested(second_ticket),
                    0,
                    now + DEVICE_REQUEST_DEADLINE,
                    false,
                ),
                second_ticket,
                false,
            ),
            // From rebuilding on a backoff.
            rebuilding(
                "a backoff waits for its end",
                backoff(),
                Op::Read,
                2,
                now + REBUILD_CAP,
                false,
            ),
            rebuilding(
                "a backoff that ended is due",
                streak(2, 0, Pending::Until(t0)),
                Op::Read,
                2,
                t0,
                true,
            ),
            rebuilding(
                "a loss seen on a backoff leaves it",
                backoff(),
                Op::NoteLost,
                2,
                now + REBUILD_CAP,
                false,
            ),
            gave_up(
                "giving up keeps the failures so far",
                backoff(),
                Op::GiveUp,
                2,
            ),
            healthy("recovered ends a backoff", backoff(), Op::Recovered),
            failed(
                rebuilding(
                    "the third failure doubles the wait twice",
                    backoff(),
                    Op::RecordFailure,
                    3,
                    now + ms(64),
                    false,
                ),
                FailedRebuild::Again { wait: ms(64) },
            ),
            failed(
                gave_up(
                    "the tenth failure at the ceiling gives up",
                    streak(15, 9, Pending::Until(t0)),
                    Op::RecordFailure,
                    16,
                ),
                FailedRebuild::GivenUp,
            ),
            // From rebuilding with a request under way.
            waiting(
                rebuilding(
                    "a request past its deadline is overdue",
                    requested(),
                    Op::Read,
                    1,
                    now,
                    false,
                ),
                first_ticket,
                true,
            ),
            waiting(
                rebuilding(
                    "a loss seen during a request leaves it",
                    requested(),
                    Op::NoteLost,
                    1,
                    now,
                    false,
                ),
                first_ticket,
                true,
            ),
            gave_up("giving up drops the request", requested(), Op::GiveUp, 1),
            healthy("recovered drops the request", requested(), Op::Recovered),
            failed(
                rebuilding(
                    "a failure clears the request and backs off",
                    requested(),
                    Op::RecordFailure,
                    2,
                    now + ms(32),
                    false,
                ),
                FailedRebuild::Again { wait: ms(32) },
            ),
            waiting(
                rebuilding(
                    "a new request replaces the old one",
                    requested(),
                    Op::NoteRequested(second_ticket),
                    1,
                    now + DEVICE_REQUEST_DEADLINE,
                    false,
                ),
                second_ticket,
                false,
            ),
            // From given up.
            gave_up("given up needs no wake", given_up(), Op::Read, 16),
            gave_up(
                "a loss seen while given up stays given up",
                given_up(),
                Op::NoteLost,
                16,
            ),
            gave_up(
                "giving up again changes nothing",
                given_up(),
                Op::GiveUp,
                16,
            ),
            healthy("recovered ends a give-up", given_up(), Op::Recovered),
            failed(
                gave_up(
                    "a failure after the give-up is counted and stays given up",
                    given_up(),
                    Op::RecordFailure,
                    17,
                ),
                FailedRebuild::GivenUp,
            ),
            gave_up(
                "a given-up device records no request",
                given_up(),
                Op::NoteRequested(second_ticket),
                16,
            ),
        ];

        for Row {
            name,
            mut start,
            op,
            failed,
            health,
            next_attempt_at,
            due,
            requested,
            overdue,
        } in rows
        {
            let outcome = match op {
                Op::Read => None,
                Op::NoteLost => {
                    start.note_lost();
                    None
                }
                Op::GiveUp => {
                    start.give_up();
                    None
                }
                Op::Recovered => {
                    start.recovered();
                    None
                }
                Op::RecordFailure => Some(start.record_failure(now)),
                Op::NoteRequested(ticket) => {
                    start.note_requested(ticket, now);
                    None
                }
            };
            assert_eq!(outcome, failed, "{name}: the failure's outcome");
            assert_eq!(start.health(), health, "{name}: health");
            assert_eq!(
                start.next_attempt_at(now),
                next_attempt_at,
                "{name}: next attempt"
            );
            assert_eq!(start.is_due(now), due, "{name}: due");
            assert_eq!(start.requested(), requested, "{name}: request");
            assert_eq!(start.is_request_overdue(now), overdue, "{name}: overdue");
        }
    }
}
