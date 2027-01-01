//! The threads a client's requests run on: a few for each origin, kept for
//! the next request.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::panic::{catch, discard_payload};
use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard, WaitEnd};
use flui_platform::http::HttpError;

/// The threads of one client, and so its requests under way.
pub(super) const MOST: usize = 64;

/// The places an origin has whatever the others ask for: the connections a
/// browser opens to a server that speaks HTTP/1.1. The next request waits for
/// one of them rather than for a handshake of its own.
pub(super) const SURE: usize = 6;

/// The places an origin may take when one connection to it carries them all.
pub(super) const MULTIPLEXED: usize = 32;

/// The places past the sure ones, for every origin together: as many as one
/// origin can take, so the sure places of six origins are left whatever the
/// others hold.
pub(super) const SHARED: usize = MULTIPLEXED - SURE;

const _: () = assert!(MOST - SHARED >= 6 * SURE);

/// How long a thread with nothing to do stays for the next request.
pub(super) const IDLE: Duration = Duration::from_secs(10);

/// What a thread does with a request it takes: the job goes on at another
/// origin when it answers one.
pub(super) type Job = Box<dyn FnOnce(&Place<'_>) -> Option<MovedJob> + Send>;

/// A job that goes on at another origin, or at the disk, where it waits for a
/// place.
pub(super) struct MovedJob {
    pub(super) origin: Arc<str>,
    pub(super) job: Job,
    /// Whether somebody waits for it: the others go behind.
    pub(super) is_awaited: bool,
}

/// A job's place at its origin.
pub(super) struct Place<'a> {
    workers: &'a Arc<Workers>,
    origin: &'a str,
}

impl Place<'_> {
    /// Says whether one connection to the origin carries many requests: it
    /// has more places then.
    pub(super) fn set_multiplexed(&self, multiplexes: bool) {
        let mut state = self.workers.state.lock();
        let Some(origin) = state.origins.get_mut(self.origin) else {
            return;
        };
        if std::mem::replace(&mut origin.multiplexes, multiplexes) != multiplexes {
            // A thread that cannot start is not this job's failure, and its
            // own thread takes the next job.
            let _ = self.workers.staff(&mut state, 0);
        }
    }
}

/// A client's threads and what waits for them.
///
/// A thread that looks for a job takes it from the origin with the fewest
/// under way, among those that wait the one that waits longest, so an origin
/// with many requests keeps no other waiting. A job that nobody waits for goes
/// when no thread could take another. The disk, where the kept answers lie, is
/// one origin more, with the same places (ADR-0612 §3).
pub(super) struct Workers {
    /// How long a thread waits for a job: [`IDLE`], less in a test.
    idle_for: Duration,
    state: CrossThreadMutex<State>,
    changed: CrossThreadCondvar,
    /// The next thread does not start.
    #[cfg(test)]
    pub(super) fail_next_spawn: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct State {
    /// The origins with a job under way or waiting.
    #[expect(
        clippy::disallowed_types,
        reason = "keyed by the origins the application and its content request"
    )]
    origins: std::collections::HashMap<Arc<str>, Origin>,
    /// The places taken of the [`SHARED`] ones.
    shared: usize,
    /// The next waiting job's turn. One is taken per request and redirect, so
    /// 2^64 is not reached.
    turn: u64,
    threads: usize,
    /// The threads that wait for a job.
    idle: usize,
    /// The threads started that did not look for a job yet.
    starting: usize,
    closed: bool,
}

#[derive(Default)]
struct Origin {
    /// The jobs under way.
    taken: usize,
    /// The jobs that wait, each with its turn.
    waiting: VecDeque<(u64, Job)>,
    /// Those that nobody waits for, which go when none of the others is left.
    behind: VecDeque<(u64, Job)>,
    /// Whether the last answer came over a connection that carries many.
    multiplexes: bool,
}

impl Origin {
    /// How many jobs that wait could start in the origin's sure places, and
    /// how many more in shared ones.
    fn startable(&self) -> (usize, usize) {
        let waiting = self.waiting.len() + self.behind.len();
        let sure = waiting.min(SURE.saturating_sub(self.taken));
        let shared = if self.multiplexes {
            (waiting - sure).min(MULTIPLEXED.saturating_sub(self.taken + sure))
        } else {
            0
        };
        (sure, shared)
    }

    /// Whether the next job is one that nobody waits for, and its turn.
    fn next(&self) -> Option<(bool, u64)> {
        let awaited = self.waiting.front().map(|(turn, _)| (false, *turn));
        awaited.or_else(|| self.behind.front().map(|(turn, _)| (true, *turn)))
    }

    fn is_done_with(&self) -> bool {
        self.taken == 0 && self.waiting.is_empty() && self.behind.is_empty()
    }
}

impl State {
    /// How many jobs that wait a thread could take now.
    fn startable(&self) -> usize {
        let (sure, shared) = self
            .origins
            .values()
            .map(Origin::startable)
            .fold((0, 0), |all, one| (all.0 + one.0, all.1 + one.1));
        sure + shared.min(SHARED - self.shared)
    }

    /// Has `job` wait for a place at `origin`, behind the others if it is not
    /// awaited.
    fn wait(&mut self, origin: &str, job: Job, is_awaited: bool) {
        let turn = self.turn;
        self.turn += 1;
        if !self.origins.contains_key(origin) {
            self.origins.insert(Arc::from(origin), Origin::default());
        }
        let Some(entry) = self.origins.get_mut(origin) else {
            return;
        };
        let queue = if is_awaited {
            &mut entry.waiting
        } else {
            &mut entry.behind
        };
        queue.push_back((turn, job));
    }

    /// The job to start next, and its origin, whose place it takes.
    fn take(&mut self) -> Option<(Arc<str>, Job)> {
        let shares = self.shared < SHARED;
        let (origin, _) = self
            .origins
            .iter()
            .filter(|(_, entry)| {
                let (sure, shared) = entry.startable();
                sure > 0 || (shares && shared > 0)
            })
            .filter_map(|(origin, entry)| {
                let (is_behind, turn) = entry.next()?;
                Some((origin, (is_behind, entry.taken, turn)))
            })
            .min_by_key(|(_, order)| *order)?;
        let origin = Arc::clone(origin);
        let entry = self.origins.get_mut(&origin)?;
        let (_, job) = (entry.waiting.pop_front()).or_else(|| entry.behind.pop_front())?;
        entry.taken += 1;
        if entry.taken > SURE {
            self.shared += 1;
        }
        Some((origin, job))
    }

    /// A job at `origin` left its place.
    fn leave(&mut self, origin: &str) {
        let Some(entry) = self.origins.get_mut(origin) else {
            return;
        };
        if entry.taken > SURE {
            self.shared -= 1;
        }
        entry.taken -= 1;
        if entry.is_done_with() {
            self.origins.remove(origin);
        }
    }

    /// Takes back the job that waits last at `origin`.
    fn take_back(&mut self, origin: &str) -> Option<Job> {
        let entry = self.origins.get_mut(origin)?;
        let (_, job) = entry.waiting.pop_back()?;
        if entry.is_done_with() {
            self.origins.remove(origin);
        }
        Some(job)
    }
}

impl Workers {
    pub(super) fn new(idle_for: Duration) -> Self {
        Self {
            idle_for,
            state: CrossThreadMutex::default(),
            changed: CrossThreadCondvar::default(),
            #[cfg(test)]
            fail_next_spawn: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Run `job`, which sends to `origin`, once there is a place for it.
    ///
    /// # Errors
    ///
    /// [`HttpError::Host`] when no thread runs and none can start.
    pub(super) fn run(self: &Arc<Self>, origin: &str, job: Job) -> Result<(), HttpError> {
        let mut state = self.state.lock();
        state.wait(origin, job, true);
        match self.staff(&mut state, 0) {
            // The threads there are get to it.
            Err(error) if state.threads == 0 => {
                let refused = state.take_back(origin);
                drop(state);
                // Outside the lock: the job holds the request.
                drop(refused);
                Err(HttpError::Host {
                    detail: format!("starting the request's thread: {error}"),
                })
            }
            _ => Ok(()),
        }
    }

    /// Sees that every job that can start has a thread to take it, beside the
    /// `free` threads that are about to look for one: wakes those that wait,
    /// and starts more.
    fn staff(
        self: &Arc<Self>,
        state: &mut CrossThreadMutexGuard<'_, State>,
        free: usize,
    ) -> std::io::Result<()> {
        let startable = state.startable();
        if startable > 0 && state.idle > 0 {
            self.changed.notify_all();
        }
        let missing = startable
            .saturating_sub(state.idle + state.starting + free)
            .min(MOST - state.threads);
        for _ in 0..missing {
            #[cfg(test)]
            if self
                .fail_next_spawn
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(std::io::Error::other("the test lets no thread start"));
            }
            let workers = Arc::clone(self);
            std::thread::Builder::new()
                .name("flui-http".to_owned())
                .spawn(move || workers.work())?;
            state.threads += 1;
            state.starting += 1;
        }
        Ok(())
    }

    /// The client is gone: a thread leaves as soon as no job can start.
    pub(super) fn close(&self) {
        self.state.lock().closed = true;
        self.changed.notify_all();
    }

    /// How many threads wait for a job.
    #[cfg(test)]
    pub(super) fn idle(&self) -> usize {
        self.state.lock().idle
    }

    /// How many threads run.
    #[cfg(test)]
    pub(super) fn threads(&self) -> usize {
        self.state.lock().threads
    }

    /// One thread: takes jobs until none comes for a while.
    fn work(self: &Arc<Self>) {
        let mut state = self.state.lock();
        state.starting -= 1;
        loop {
            let Some((origin, job)) = state.take() else {
                let until = Instant::now() + self.idle_for;
                state.idle += 1;
                let end = self.changed.wait_while_until(
                    &mut state,
                    |state| state.startable() == 0 && !state.closed,
                    until,
                );
                state.idle -= 1;
                if state.startable() == 0 && (end == WaitEnd::TimedOut || state.closed) {
                    state.threads -= 1;
                    return;
                }
                continue;
            };
            drop(state);
            let place = Place {
                workers: self,
                origin: &origin,
            };
            // The caller's waker is its own code: the thread outlives its
            // panic, and the place is given back.
            let moved = catch(|| job(&place)).unwrap_or_else(|panic| {
                discard_payload(panic.into_payload());
                None
            });
            state = self.state.lock();
            state.leave(&origin);
            if let Some(moved) = moved {
                state.wait(&moved.origin, moved.job, moved.is_awaited);
            }
            // This thread takes one of the jobs that can start now; one it
            // cannot start a thread for waits for the next that is free.
            let _ = self.staff(&mut state, 1);
        }
    }
}
