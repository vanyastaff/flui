//! The reads of a drop's data that another application serves: each runs on a
//! thread of its own, waits for a place among a few, and is answered once and
//! in time whatever the source does.
//!
//! A read is a call into the source (a content provider's stream on Android,
//! `IDataObject::GetData` on Windows) that the source may hold for as long as
//! it likes. So the owner thread never makes it: a request takes a place or
//! waits for one ([`Reads::ask`]), a watch answers what passes its deadline
//! ([`watch`]), and a cancel worker asks the source to let go of a read nobody
//! waits for ([`cancel_all`]), since that call may block too. A read keeps its
//! place until its thread is out of the source, so a source that never answers
//! holds [`MAX_READS`] threads at most.
//!
//! What a host reads, and how a read in progress is stopped, are the host's;
//! [`Reads`] holds the order, the deadlines and the answers, with no OS call,
//! and [`settle`] does what a change of it left.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{DataTransferId, IdMint, panic::FirstPanic};
use flui_platform::transfer::data::{
    TransferCompleter, TransferError, TransferPayload, TransferRequest,
};
use rustc_hash::FxHashMap;

#[cfg(test)]
mod tests;

/// At most this many reads run at once, each on a thread of its own: the most
/// reads of another application's data the host runs at once
/// ([`MAX_PROVIDER_READS`](crate::host::MAX_PROVIDER_READS)). More wait their
/// turn, as the X11 and Wayland targets' fetches do.
pub(super) const MAX_READS: usize = crate::host::MAX_PROVIDER_READS;

/// At most this many reads wait for a place; a request past them is refused
/// [`TransferError::Busy`]. One whose request was dropped gives its entry back
/// when the next is asked for.
pub(super) const MAX_WAITING: usize = 64;

/// How long a request may take from when it is accepted, its wait for a place
/// included, as the X11 and Wayland targets give a fetch: past it the request
/// is answered [`TransferError::TimedOut`] and its read is stopped.
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// How often the watch tries again to start a cancel worker that could not
/// start ([`Reads::uncancel`]).
pub(super) const CANCEL_RETRY: Duration = Duration::from_secs(1);

/// A read that found a place, to run on a thread of its own: it enters the
/// source with [`Reads::begin`] and gives its place back with
/// [`Reads::finish`], under its `ticket`.
#[derive(Debug)]
pub(super) struct Placed<J> {
    /// The read's place among the [`MAX_READS`].
    pub(super) ticket: NonZeroU64,
    /// What to read.
    pub(super) job: J,
}

/// What a change of the reads leaves to do once they are unlocked: no
/// completer is completed, no thread started and no source called with them
/// locked.
#[derive(Debug)]
pub(super) struct After<J> {
    /// Reads that found a place, to start.
    pub(super) start: Vec<Placed<J>>,
    /// Requests to answer [`TransferError::SourceGone`]: their offer retired,
    /// or their read could not start.
    pub(super) gone: Vec<TransferCompleter>,
    /// Requests to answer [`TransferError::TimedOut`]: their read passed
    /// [`READ_TIMEOUT`].
    pub(super) timed_out: Vec<TransferCompleter>,
    /// Whether the cancel worker must start, which stops the reads queued for
    /// it ([`Reads::next_cancel`]) off the owner thread and the watch.
    pub(super) cancel_worker: bool,
    /// Whether a watch must start, which ends the reads that pass their
    /// deadline ([`Reads::expire`]).
    pub(super) watch: bool,
}

// Not derived: a derive would ask for `J: Default`.
impl<J> Default for After<J> {
    fn default() -> Self {
        Self {
            start: Vec::new(),
            gone: Vec::new(),
            timed_out: Vec::new(),
            cancel_worker: false,
            watch: false,
        }
    }
}

impl<J> After<J> {
    /// Whether nothing is left to do.
    #[must_use]
    pub(super) fn is_empty(&self) -> bool {
        self.start.is_empty()
            && self.gone.is_empty()
            && self.timed_out.is_empty()
            && !self.cancel_worker
            && !self.watch
    }
}

/// A read waiting for a place.
#[derive(Debug)]
struct Wanted<J> {
    offer: DataTransferId,
    job: J,
    completer: TransferCompleter,
    /// When the request times out, set when it is accepted: a read that takes
    /// a place keeps it, so it bounds the whole wait.
    deadline: Instant,
}

/// A read holding a place until its thread ends; its completer is taken when
/// the offer retires or the deadline passes first.
#[derive(Debug)]
struct Reading {
    offer: DataTransferId,
    completer: Option<TransferCompleter>,
    /// When the read times out.
    deadline: Instant,
    /// Whether its thread entered the source ([`Reads::begin`]), so a
    /// cancellation must reach it.
    entered: bool,
    /// Whether it was asked to stop.
    cancelled: bool,
}

impl Reading {
    /// Whether its request still waits for it: it was not told to stop, and
    /// the request was not dropped.
    fn is_wanted(&self) -> bool {
        !self.cancelled
            && self
                .completer
                .as_ref()
                .is_some_and(|completer| !completer.is_cancelled())
    }

    /// Stop the read: `true` when its thread is inside the source, which must
    /// be asked to let go; one that has not entered it finds nothing wanted.
    fn stop(&mut self) -> bool {
        let unblock = self.entered && !self.cancelled;
        self.cancelled = true;
        unblock
    }
}

/// The reads of a host's drops, each of a job `J`.
#[derive(Debug)]
pub(super) struct Reads<J> {
    /// The tickets of the reads.
    tickets: IdMint<NonZeroU64>,
    /// The reads holding a place, at most [`MAX_READS`].
    reading: FxHashMap<NonZeroU64, Reading>,
    /// The reads waiting for a place, in the order they were asked for, at
    /// most [`MAX_WAITING`].
    waiting: VecDeque<Wanted<J>>,
    /// Reads the cancel worker is to stop, at most one per read holding a
    /// place.
    cancels: VecDeque<NonZeroU64>,
    /// Whether the cancel worker runs ([`Self::next_cancel`]).
    cancelling: bool,
    /// Whether a watch runs ([`Self::expire`]).
    watching: bool,
}

// Not derived: a derive would ask for `J: Default`.
impl<J> Default for Reads<J> {
    fn default() -> Self {
        Self {
            tickets: IdMint::default(),
            reading: FxHashMap::default(),
            waiting: VecDeque::new(),
            cancels: VecDeque::new(),
            cancelling: false,
            watching: false,
        }
    }
}

impl<J> Reads<J> {
    /// A request at `now` for what `job` reads of `offer`: it takes a place,
    /// its read started through `after`, or waits for one; refused
    /// [`TransferError::Busy`] past [`MAX_WAITING`].
    pub(super) fn ask(
        &mut self,
        offer: DataTransferId,
        job: J,
        now: Instant,
        after: &mut After<J>,
    ) -> TransferRequest {
        // A request dropped while it waits gives its entry back now, even
        // when every place is held by a read that blocks.
        after
            .gone
            .extend(self.take_waiting(|wanted| wanted.completer.is_cancelled()));
        if self.waiting.len() >= MAX_WAITING {
            return TransferRequest::ready(Err(TransferError::Busy));
        }
        let (request, completer) = TransferRequest::pending();
        self.waiting.push_back(Wanted {
            offer,
            job,
            completer,
            deadline: now + READ_TIMEOUT,
        });
        // The watch times it while it waits too.
        self.ensure_watch(after);
        self.start_waiting(now, after);
        // Cancellations a worker could not start for try again.
        self.queue_cancels(Vec::new(), after);
        request
    }

    /// Take the waiting reads that match out of the queue, the others keeping
    /// their order: the requests to answer.
    fn take_waiting(&mut self, matches: impl Fn(&Wanted<J>) -> bool) -> Vec<TransferCompleter> {
        let (taken, kept): (VecDeque<Wanted<J>>, VecDeque<Wanted<J>>) =
            std::mem::take(&mut self.waiting)
                .into_iter()
                .partition(matches);
        self.waiting = kept;
        taken.into_iter().map(|wanted| wanted.completer).collect()
    }

    /// A watch starts through `after` when none runs.
    fn ensure_watch(&mut self, after: &mut After<J>) {
        if !self.watching {
            self.watching = true;
            after.watch = true;
        }
    }

    /// Give the waiting reads the places the running ones leave, in order,
    /// each keeping the deadline its request was accepted with; one whose
    /// request was dropped meanwhile is let go of, and one past its deadline
    /// at `now` times out.
    fn start_waiting(&mut self, now: Instant, after: &mut After<J>) {
        while self.reading.len() < MAX_READS {
            let Some(wanted) = self.waiting.pop_front() else {
                return;
            };
            if wanted.completer.is_cancelled() {
                after.gone.push(wanted.completer);
                continue;
            }
            if wanted.deadline <= now {
                after.timed_out.push(wanted.completer);
                continue;
            }
            let Ok(ticket) = self.tickets.next() else {
                after.gone.push(wanted.completer);
                continue;
            };
            self.reading.insert(
                ticket,
                Reading {
                    offer: wanted.offer,
                    completer: Some(wanted.completer),
                    deadline: wanted.deadline,
                    entered: false,
                    cancelled: false,
                },
            );
            after.start.push(Placed {
                ticket,
                job: wanted.job,
            });
            self.ensure_watch(after);
        }
    }

    /// The thread of the read under `ticket` is about to enter the source:
    /// `true` when its request still waits for it (its offer is live, its
    /// deadline not passed, its request not dropped), from when a cancellation
    /// is sent to it; `false` when it should not read.
    #[must_use]
    pub(super) fn begin(&mut self, ticket: NonZeroU64) -> bool {
        let Some(reading) = self.reading.get_mut(&ticket) else {
            return false;
        };
        reading.entered = reading.is_wanted();
        reading.entered
    }

    /// Whether the read under `ticket` is still waited for, which a thread
    /// that makes several calls into the source asks before each.
    #[cfg(any(windows, test))]
    #[must_use]
    pub(super) fn wants(&self, ticket: NonZeroU64) -> bool {
        self.reading.get(&ticket).is_some_and(Reading::is_wanted)
    }

    /// The read under `ticket` ended, its thread out of the source: its place
    /// goes to the next waiting read, and its completer is returned to answer,
    /// `None` when its offer retired or its deadline passed first and it was
    /// answered already.
    pub(super) fn finish(
        &mut self,
        ticket: NonZeroU64,
        now: Instant,
        after: &mut After<J>,
    ) -> Option<TransferCompleter> {
        let reading = self.reading.remove(&ticket);
        // Its thread is out of the source: nothing is left to stop.
        self.cancels.retain(|queued| *queued != ticket);
        self.start_waiting(now, after);
        reading.and_then(|reading| reading.completer)
    }

    /// The watch's turn at `now`: each read past its deadline is answered
    /// [`TransferError::TimedOut`] and stopped, keeping its place until its
    /// thread ends, and each request still waiting for a place past its
    /// deadline is answered the same and let go of. Returns when to look
    /// again, the earliest deadline still to come, or [`CANCEL_RETRY`] from
    /// `now` while cancellations wait for a worker that could not start, which
    /// this turn starts again; `None` ends the watch, and the next request
    /// starts another.
    pub(super) fn expire(&mut self, now: Instant, after: &mut After<J>) -> Option<Instant> {
        // Cancellations queued with no worker are left by one that could not
        // start ([`Self::uncancel`]): the watch stays to try again.
        let mut next = (!self.cancelling && !self.cancels.is_empty()).then(|| now + CANCEL_RETRY);
        let mut unblock = Vec::new();
        for (ticket, reading) in &mut self.reading {
            if reading.cancelled {
                continue;
            }
            if reading.deadline <= now {
                after.timed_out.extend(reading.completer.take());
                if reading.stop() {
                    unblock.push(*ticket);
                }
            } else {
                next = Some(next.map_or(reading.deadline, |next| next.min(reading.deadline)));
            }
        }
        // A waiting request times out where it waits: no read has to end for
        // it, so reads that block for good hold up no deadline.
        after
            .timed_out
            .extend(self.take_waiting(|wanted| wanted.deadline <= now));
        if let Some(first) = self.waiting.iter().map(|wanted| wanted.deadline).min() {
            next = Some(next.map_or(first, |next| next.min(first)));
        }
        self.watching = next.is_some();
        self.queue_cancels(unblock, after);
        next
    }

    /// Queue `tickets` for the cancel worker, starting it through `after` when
    /// none runs.
    fn queue_cancels(&mut self, tickets: Vec<NonZeroU64>, after: &mut After<J>) {
        self.cancels.extend(tickets);
        if !self.cancelling && !self.cancels.is_empty() {
            self.cancelling = true;
            after.cancel_worker = true;
        }
    }

    /// The cancel worker's next read to stop; `None` ends the worker, and the
    /// next read stopped inside the source starts another.
    fn next_cancel(&mut self) -> Option<NonZeroU64> {
        let next = self.cancels.pop_front();
        self.cancelling = next.is_some();
        next
    }

    /// The cancel worker could not start: the watch tries again each
    /// [`CANCEL_RETRY`], a watch starting through `after` when none runs, and
    /// so does the next read stopped or asked for.
    fn uncancel(&mut self, after: &mut After<J>) {
        self.cancelling = false;
        self.ensure_watch(after);
    }

    /// The watch could not start, so nothing would time the accepted requests:
    /// each waiting one and each running read is refused
    /// [`TransferError::SourceGone`] through `after`, a running read stopped,
    /// and the next request tries for a watch again.
    fn unwatched(&mut self, after: &mut After<J>) {
        self.watching = false;
        after.gone.extend(self.take_waiting(|_| true));
        let unblock = self.stop_reading(|_| true, after);
        // Only reads it stopped ask for the worker: a worker and a watch that
        // both cannot start do not ask for each other in turn.
        if !unblock.is_empty() {
            self.queue_cancels(unblock, after);
        }
    }

    /// `offer` retired: its reads are answered
    /// [`TransferError::SourceGone`] through `after`, the waiting let go of
    /// and the running stopped, each keeping its place until its thread ends.
    pub(super) fn retire(&mut self, offer: DataTransferId, after: &mut After<J>) {
        let unblock = self.stop_reading(|reading| reading.offer == offer, after);
        after
            .gone
            .extend(self.take_waiting(|wanted| wanted.offer == offer));
        self.queue_cancels(unblock, after);
    }

    /// Refuse the running reads that match and stop them: the ones inside the
    /// source, which must be asked to let go.
    fn stop_reading(
        &mut self,
        matches: impl Fn(&Reading) -> bool,
        after: &mut After<J>,
    ) -> Vec<NonZeroU64> {
        let mut unblock = Vec::new();
        for (ticket, reading) in &mut self.reading {
            if reading.cancelled || !matches(reading) {
                continue;
            }
            after.gone.extend(reading.completer.take());
            if reading.stop() {
                unblock.push(*ticket);
            }
        }
        unblock
    }

    /// Whether a request for `offer` is still to be answered.
    #[cfg(any(windows, test))]
    #[must_use]
    pub(super) fn owes(&self, offer: DataTransferId) -> bool {
        self.waiting.iter().any(|wanted| wanted.offer == offer)
            || self
                .reading
                .values()
                .any(|reading| reading.offer == offer && reading.completer.is_some())
    }
}

/// What the threads of a host's reads share under one lock: the reads, alone
/// or among what else the host keeps of its drops.
pub(super) trait HoldsReads: Send {
    /// What the host reads.
    type Job;

    /// The reads.
    fn reads(&mut self) -> &mut Reads<Self::Job>;
}

impl<J: Send> HoldsReads for Reads<J> {
    type Job = J;

    fn reads(&mut self) -> &mut Self {
        self
    }
}

/// The watch over the reads, on a thread of its own: at each deadline the
/// reads past it time out ([`Reads::expire`]), `run` does what that left with
/// them unlocked, and `sleep` waits for the next deadline read from `now`. It
/// ends when no read is left to time, which clears the watch's flag under the
/// lock. A panic in `run` (a waker's, a subscriber's) is held while the watch
/// goes on, so no later deadline is missed, and raised once it has ended.
pub(super) fn watch<H: HoldsReads>(
    held: &CrossThreadMutex<H>,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Instant),
    mut run: impl FnMut(After<H::Job>),
) {
    let mut failure = FirstPanic::new();
    loop {
        let mut after = After::default();
        let next = held.lock().reads().expire(now(), &mut after);
        failure.contain(|| run(after));
        let Some(next) = next else {
            break;
        };
        sleep(next);
    }
    failure.resume();
}

/// The cancel worker, on a thread of its own: `cancel` stops each read queued
/// for it, with the reads unlocked, so a cancellation that blocks in the
/// source delays neither the owner thread nor the watch. It ends when the
/// queue is empty, which clears its flag under the lock; a panic in `cancel`
/// is held while the rest are stopped and raised once it has ended.
pub(super) fn cancel_all<H: HoldsReads>(
    held: &CrossThreadMutex<H>,
    mut cancel: impl FnMut(NonZeroU64),
) {
    let mut failure = FirstPanic::new();
    loop {
        let next = held.lock().reads().next_cancel();
        let Some(ticket) = next else {
            break;
        };
        failure.contain(|| cancel(ticket));
    }
    failure.resume();
}

/// A thread [`settle`] asks to start.
#[derive(Debug)]
pub(super) enum Spawn<J> {
    /// The cancel worker ([`cancel_all`]).
    CancelWorker,
    /// The watch ([`watch`]).
    Watch,
    /// A read, which answers through [`Reads::finish`].
    Read(Placed<J>),
}

/// Do what a change of the reads left, with them unlocked: answer the requests
/// whose offer retired or whose read timed out, then start the cancel worker,
/// the watch and the reads that found a place through `spawn`, at `now`. A
/// thread that cannot start leaves no accepted request unanswered: without the
/// watch no request waits with no deadline, so every waiting request and
/// running read is refused [`TransferError::SourceGone`] and none of the reads
/// just placed is started; a read that cannot start is refused the same and
/// gives its place on; the cancel worker that cannot start is tried again by
/// the watch. A waker's panic is raised once everything is done.
pub(super) fn settle<H: HoldsReads>(
    held: &CrossThreadMutex<H>,
    mut after: After<H::Job>,
    now: impl Fn() -> Instant,
    mut spawn: impl FnMut(Spawn<H::Job>) -> std::io::Result<()>,
) {
    let mut failure = FirstPanic::new();
    while !after.is_empty() {
        for completer in std::mem::take(&mut after.gone) {
            failure.contain(|| completer.complete(Err(TransferError::SourceGone)));
        }
        for completer in std::mem::take(&mut after.timed_out) {
            failure.contain(|| completer.complete(Err(TransferError::TimedOut)));
        }
        if std::mem::take(&mut after.cancel_worker)
            && let Err(error) = spawn(Spawn::CancelWorker)
        {
            failure.contain(|| {
                tracing::warn!(%error, "no thread to cancel the reads of a drop");
            });
            held.lock().reads().uncancel(&mut after);
        }
        let mut unwatched = false;
        if std::mem::take(&mut after.watch)
            && let Err(error) = spawn(Spawn::Watch)
        {
            failure.contain(|| {
                tracing::warn!(%error, "no thread to time the reads of a drop");
            });
            held.lock().reads().unwatched(&mut after);
            unwatched = true;
        }
        for read in std::mem::take(&mut after.start) {
            let ticket = read.ticket;
            if !unwatched {
                let Err(error) = spawn(Spawn::Read(read)) else {
                    continue;
                };
                failure.contain(|| {
                    tracing::warn!(%error, "no thread to read a drop");
                });
            }
            let completer = held.lock().reads().finish(ticket, now(), &mut after);
            after.gone.extend(completer);
        }
    }
    failure.resume();
}

/// Where a host's reads read from: the call into the source that serves the
/// data, how a call in progress is stopped, and the state its threads share.
/// Each read's thread, the watch and the cancel worker hold a clone.
pub(super) trait ReadSource: Clone + Send + 'static {
    /// What the threads share under one lock.
    type Held: HoldsReads<Job: Send> + 'static;

    /// The state the reads are kept in.
    fn held(&self) -> &CrossThreadMutex<Self::Held>;

    /// What `job` names, read on the calling thread, which is the read's own
    /// and may block here.
    ///
    /// # Errors
    ///
    /// Why nothing was read: the source failed, is gone, or gave more than the
    /// request takes.
    fn read(&self, ticket: NonZeroU64, job: JobOf<Self>) -> Result<TransferPayload, TransferError>;

    /// Make the read under `ticket`, whose thread is inside [`Self::read`],
    /// come back early where the platform can. On the cancel worker, which may
    /// block here.
    fn cancel(&self, ticket: NonZeroU64);

    /// Requests may have been answered, for a host that waits for them
    /// ([`Reads::owes`]). On the thread that answered them, the owner's
    /// included.
    fn settled(&self) {}
}

/// What the reads of a [`ReadSource`] read.
type JobOf<S> = <<S as ReadSource>::Held as HoldsReads>::Job;

/// Do what a change of the reads of `source` left ([`settle`]), on the real
/// clock and real threads.
pub(super) fn run<S: ReadSource>(source: &S, after: After<JobOf<S>>) {
    let mut failure = FirstPanic::new();
    failure.contain(|| settle(source.held(), after, Instant::now, |job| spawn(source, job)));
    failure.contain(|| source.settled());
    failure.resume();
}

/// Start the thread `job` names.
fn spawn<S: ReadSource>(source: &S, job: Spawn<JobOf<S>>) -> std::io::Result<()> {
    let source = source.clone();
    let thread = std::thread::Builder::new();
    match job {
        Spawn::CancelWorker => thread
            .name("flui-drop-cancel".to_owned())
            .spawn(move || cancel_all(source.held(), |ticket| source.cancel(ticket))),
        Spawn::Watch => thread.name("flui-drop-watch".to_owned()).spawn(move || {
            watch(
                source.held(),
                Instant::now,
                |next| std::thread::sleep(next.saturating_duration_since(Instant::now())),
                |after| run(&source, after),
            );
        }),
        Spawn::Read(read) => thread
            .name("flui-drop-read".to_owned())
            .spawn(move || read_on_thread(&source, read)),
    }
    .map(drop)
}

/// Read what `read` names unless its request is gone, and answer it unless its
/// offer retired or its deadline passed first; then hand its place on.
fn read_on_thread<S: ReadSource>(source: &S, read: Placed<JobOf<S>>) {
    let mut failure = FirstPanic::new();
    let Placed { ticket, job } = read;
    let wanted = source.held().lock().reads().begin(ticket);
    let result = if wanted {
        failure
            .contain(|| source.read(ticket, job))
            .unwrap_or(Err(TransferError::SourceGone))
    } else {
        Err(TransferError::SourceGone)
    };
    let mut after = After::default();
    let completer = source
        .held()
        .lock()
        .reads()
        .finish(ticket, Instant::now(), &mut after);
    if let Some(completer) = completer {
        failure.contain(|| completer.complete(result));
    }
    failure.contain(|| run(source, after));
    failure.resume();
}
