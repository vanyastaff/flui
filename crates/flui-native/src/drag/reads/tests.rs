//! The reads of a drop's data (`drag::reads`): their places, their deadlines,
//! the answers each request gets once, and the threads that run them, which
//! the last cases start for real.

use crate::host::{MAX_TRANSFERS, MAX_WAITING_TRANSFERS, TRANSFER_TIMEOUT};
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};
use flui_foundation::{DataTransferId, generation::Generation};
use flui_platform::transfer::data::{TransferError, TransferPayload, TransferRequest};

use super::{After, CANCEL_RETRY, Placed, ReadSource, Reads, Spawn, run};

/// What a read of these tests reads: the text it answers.
type Job = &'static str;

/// The offer in `slot` of a table.
fn offer(slot: u32) -> DataTransferId {
    DataTransferId::new_gen(slot, Generation::FIRST)
}

/// A request of `id` at `now`.
fn wanted(
    reads: &mut Reads<Job>,
    id: DataTransferId,
    now: Instant,
    after: &mut After<Job>,
) -> TransferRequest {
    reads.ask(id, "read", now, after)
}

fn poll(request: &mut TransferRequest) -> Poll<Result<TransferPayload, TransferError>> {
    Pin::new(request).poll(&mut Context::from_waker(Waker::noop()))
}

/// At most four reads run at once: a fifth request waits for a place, takes
/// the first one a read leaves, and is answered by its own read alone.
fn reads_wait_for_a_place() {
    let mut reads = Reads::default();
    let mut after = After::default();
    let jobs = ["first", "second", "third", "fourth", "fifth"];
    assert_eq!(jobs.len(), MAX_TRANSFERS + 1);
    let mut requests: Vec<TransferRequest> = jobs
        .iter()
        .map(|job| reads.ask(offer(0), *job, Instant::now(), &mut after))
        .collect();
    let started: Vec<Placed<Job>> = std::mem::take(&mut after.start);
    assert!(after.gone.is_empty());
    assert!(
        started
            .iter()
            .map(|read| read.job)
            .eq(jobs[..MAX_TRANSFERS].iter().copied()),
        "in the order they were asked for, the fifth waiting: {started:?}"
    );
    assert!(started.iter().all(|read| reads.begin(read.ticket)));

    let completer = reads
        .finish(started[0].ticket, Instant::now(), &mut after)
        .expect("a live read answers its request");
    completer.complete(Ok(TransferPayload::Text("first".to_owned())));
    let [next]: [Placed<Job>; 1] = std::mem::take(&mut after.start)
        .try_into()
        .expect("the fifth starts");
    assert_eq!(next.job, "fifth");
    assert!(
        started.iter().all(|read| read.ticket != next.ticket),
        "each read has its own ticket"
    );
    assert!(matches!(
        poll(&mut requests[0]),
        Poll::Ready(Ok(TransferPayload::Text(text))) if text == "first"
    ));
    for request in &mut requests[1..] {
        assert!(poll(request).is_pending(), "the others are still reading");
    }
    assert!(
        reads
            .finish(started[0].ticket, Instant::now(), &mut after)
            .is_none(),
        "a read answers once"
    );
}

/// A read inside the source that asks between two calls whether it is still
/// waited for learns of its request dropped, its offer retired and its
/// deadline passed.
fn a_read_learns_that_nobody_waits_for_it() {
    let mut reads = Reads::default();
    let now = Instant::now();
    let mut after = After::default();
    let dropped = wanted(&mut reads, offer(0), now, &mut after);
    let _retired = wanted(&mut reads, offer(1), now, &mut after);
    let _expired = wanted(&mut reads, offer(2), now, &mut after);
    let tickets: Vec<_> = after.start.iter().map(|read| read.ticket).collect();
    for ticket in &tickets {
        assert!(reads.begin(*ticket));
    }
    let still_wanted = |reads: &Reads<_>| -> Vec<bool> {
        tickets.iter().map(|ticket| reads.wants(*ticket)).collect()
    };
    assert_eq!(still_wanted(&reads), [true, true, true]);
    drop(dropped);
    assert_eq!(still_wanted(&reads), [false, true, true]);
    reads.retire(offer(1), &mut After::default());
    assert_eq!(still_wanted(&reads), [false, false, true]);
    let _ = reads.expire(now + TRANSFER_TIMEOUT, &mut After::default());
    assert_eq!(still_wanted(&reads), [false, false, false]);
}

/// A retired offer's reads answer `SourceGone` at once, the running and the
/// waiting, and nothing is owed to it; a running read keeps its place until
/// its thread ends, and what it reads late answers nothing. Another offer's
/// reads go on.
fn a_retired_offer_answers_its_reads() {
    let mut reads = Reads::default();
    let (first, second) = (offer(0), offer(1));
    let mut after = After::default();
    assert!(!reads.owes(first), "nothing was asked for");
    let mut ours: Vec<TransferRequest> = (0..=MAX_TRANSFERS)
        .map(|_| wanted(&mut reads, first, Instant::now(), &mut after))
        .collect();
    let mut theirs = reads.ask(second, "theirs", Instant::now(), &mut after);
    let running = std::mem::take(&mut after.start);
    assert_eq!(running.len(), MAX_TRANSFERS);
    assert!(reads.owes(first) && reads.owes(second));

    reads.retire(first, &mut after);
    assert!(
        after.start.is_empty(),
        "the running reads keep their places"
    );
    assert_eq!(
        after.gone.len(),
        MAX_TRANSFERS + 1,
        "the running and the waiting"
    );
    for completer in std::mem::take(&mut after.gone) {
        completer.complete(Err(TransferError::SourceGone));
    }
    for request in &mut ours {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::SourceGone))
        ));
    }
    assert!(!reads.owes(first), "each of its requests is answered");
    assert!(
        running.iter().all(|read| !reads.begin(read.ticket)),
        "nothing waits for them"
    );
    assert!(poll(&mut theirs).is_pending());
    assert!(reads.owes(second), "a waiting request is owed its answer");

    assert!(
        reads
            .finish(running[0].ticket, Instant::now(), &mut after)
            .is_none(),
        "a late read answers nothing"
    );
    let [next]: [Placed<Job>; 1] = std::mem::take(&mut after.start)
        .try_into()
        .expect("the other offer's read starts");
    assert_eq!(next.job, "theirs");
    assert!(reads.owes(second), "and so is a running one");
    reads
        .finish(next.ticket, Instant::now(), &mut after)
        .expect("its request waits")
        .complete(Ok(TransferPayload::Text("second".to_owned())));
    assert!(matches!(poll(&mut theirs), Poll::Ready(Ok(_))));
    assert!(!reads.owes(second));

    reads.retire(first, &mut after);
    assert!(after.gone.is_empty(), "retiring it again answers nothing");
}

/// A request dropped while its read waits is let go of when a place frees,
/// and one dropped while it reads is no longer wanted.
fn a_dropped_request_gives_up_its_read() {
    let mut reads = Reads::default();
    let id = offer(0);
    let mut after = After::default();
    let mut requests: Vec<TransferRequest> = (0..MAX_TRANSFERS)
        .map(|_| wanted(&mut reads, id, Instant::now(), &mut after))
        .collect();
    let running = std::mem::take(&mut after.start);
    drop(wanted(&mut reads, id, Instant::now(), &mut after));
    let kept = wanted(&mut reads, id, Instant::now(), &mut after);
    drop(requests.pop());
    assert!(
        !reads.begin(running[MAX_TRANSFERS - 1].ticket),
        "its request is gone"
    );

    assert!(
        reads
            .finish(running[0].ticket, Instant::now(), &mut after)
            .is_some()
    );
    assert_eq!(after.gone.len(), 1, "the dropped request is let go of");
    let [next]: [Placed<Job>; 1] = std::mem::take(&mut after.start)
        .try_into()
        .expect("the kept one starts");
    assert!(reads.begin(next.ticket));
    drop(kept);
}

/// While every place is held by a read that blocks, at most `MAX_WAITING_TRANSFERS`
/// reads wait and the next request is refused `Busy`; a request dropped while
/// it waits gives its entry back at the next request, so asking and dropping
/// without end never fills the queue.
fn waiting_reads_are_bounded() {
    let mut reads = Reads::default();
    let id = offer(0);
    let mut after = After::default();
    let _running: Vec<TransferRequest> = (0..MAX_TRANSFERS)
        .map(|_| wanted(&mut reads, id, Instant::now(), &mut after))
        .collect();
    assert_eq!(after.start.len(), MAX_TRANSFERS, "every place is held");

    for _ in 0..4 * MAX_WAITING_TRANSFERS {
        drop(wanted(&mut reads, id, Instant::now(), &mut after));
    }
    let mut waiting: Vec<TransferRequest> = (0..MAX_WAITING_TRANSFERS)
        .map(|_| wanted(&mut reads, id, Instant::now(), &mut after))
        .collect();
    assert_eq!(
        after.gone.len(),
        4 * MAX_WAITING_TRANSFERS,
        "each dropped request gave its entry back at the next request"
    );
    assert!(waiting.iter_mut().all(|request| poll(request).is_pending()));
    let mut refused = wanted(&mut reads, id, Instant::now(), &mut after);
    assert!(
        matches!(poll(&mut refused), Poll::Ready(Err(TransferError::Busy))),
        "past the bound the request is refused"
    );
    assert_eq!(after.start.len(), MAX_TRANSFERS, "nothing else started");
}

/// A read past `TRANSFER_TIMEOUT` is answered `TimedOut` and, once inside its
/// Java read, is asked to stop exactly once; it keeps its place until its
/// thread ends, while a request waiting for that place times out where it
/// waits. One that never entered its Java read is sent no cancellation and
/// finds nothing to read. The watch looks again at the next deadline, ends
/// when no request is left to time, and the next request starts another.
fn a_read_past_its_deadline_times_out() {
    let mut reads = Reads::default();
    let id = offer(0);
    let start = Instant::now();
    let later = start + Duration::from_secs(2);
    let mut after = After::default();
    let mut first = wanted(&mut reads, id, start, &mut after);
    assert!(
        std::mem::take(&mut after.watch),
        "the first read starts the watch"
    );
    let mut rest: Vec<TransferRequest> = (1..MAX_TRANSFERS)
        .map(|_| wanted(&mut reads, id, later, &mut after))
        .collect();
    let mut queued = wanted(&mut reads, id, later, &mut after);
    assert!(!after.watch, "one watch at a time");
    let running = std::mem::take(&mut after.start);
    assert_eq!(running.len(), MAX_TRANSFERS);
    assert!(
        reads.begin(running[0].ticket),
        "the first enters its Java read"
    );

    assert_eq!(
        reads.expire(start + Duration::from_secs(4), &mut after),
        Some(start + TRANSFER_TIMEOUT),
        "nothing is due yet"
    );
    assert!(after.is_empty());

    let due = start + TRANSFER_TIMEOUT;
    assert_eq!(
        reads.expire(due, &mut after),
        Some(later + TRANSFER_TIMEOUT)
    );
    assert!(
        std::mem::take(&mut after.cancel_worker),
        "its Java read is unblocked by the cancel worker"
    );
    assert_eq!(reads.next_cancel(), Some(running[0].ticket));
    assert_eq!(reads.next_cancel(), None, "the worker ends");
    for completer in std::mem::take(&mut after.timed_out) {
        completer.complete(Err(TransferError::TimedOut));
    }

    assert!(matches!(
        poll(&mut first),
        Poll::Ready(Err(TransferError::TimedOut))
    ));
    assert!(
        after.is_empty(),
        "the queued read waits: the place is still held"
    );
    assert_eq!(
        reads.expire(due, &mut after),
        Some(later + TRANSFER_TIMEOUT)
    );
    assert!(after.is_empty(), "a read times out once");

    assert_eq!(
        reads.expire(later + TRANSFER_TIMEOUT, &mut after),
        None,
        "the watch ends"
    );
    assert_eq!(
        after.timed_out.len(),
        MAX_TRANSFERS,
        "the queued request times out where it waits, with the reads ahead of it"
    );
    assert!(!after.cancel_worker, "no thread entered those Java reads");
    for completer in std::mem::take(&mut after.timed_out) {
        completer.complete(Err(TransferError::TimedOut));
    }
    for request in rest.iter_mut().chain(std::iter::once(&mut queued)) {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::TimedOut))
        ));
    }
    assert!(
        !reads.begin(running[1].ticket),
        "a timed-out read reads nothing"
    );

    let late = later + TRANSFER_TIMEOUT + Duration::from_secs(1);
    assert!(
        reads.finish(running[0].ticket, late, &mut after).is_none(),
        "what it read late answers nothing"
    );
    assert!(after.is_empty(), "nothing waits for its place");
    let mut fresh = wanted(&mut reads, id, late, &mut after);
    let [next]: [Placed<Job>; 1] = std::mem::take(&mut after.start)
        .try_into()
        .expect("its place goes to the next request once its thread ends");
    assert!(after.watch, "the next request starts another watch");
    assert_eq!(
        reads.expire(late, &mut after),
        Some(late + TRANSFER_TIMEOUT)
    );
    assert!(reads.begin(next.ticket));
    assert!(poll(&mut fresh).is_pending());
}

/// Two reads that entered their Java reads, `MAX_TRANSFERS` placed in all: the
/// handle the tests keep of them.
fn entered_reads(
    reads: &mut Reads<Job>,
    start: Instant,
    after: &mut After<Job>,
) -> (Vec<TransferRequest>, Vec<Placed<Job>>) {
    let id = offer(0);
    let requests: Vec<TransferRequest> = (0..MAX_TRANSFERS)
        .map(|at| {
            let at = u32::try_from(at).expect("BUG: four reads");
            wanted(reads, id, start + Duration::from_secs(at.into()), after)
        })
        .collect();
    let running = std::mem::take(&mut after.start);
    after.watch = false;
    for read in &running {
        assert!(reads.begin(read.ticket));
    }
    (requests, running)
}

/// A cancellation goes to the cancel worker's queue, never to the thread
/// that timed the read out or concluded its drop: while the worker is stuck
/// in one, later deadlines still pass and queue theirs behind it, one worker
/// at a time. A read whose thread ended takes its cancellation out of the
/// queue, so the queue holds at most one per place.
fn a_stalled_cancel_delays_no_deadline() {
    let mut reads = Reads::default();
    let start = Instant::now();
    let mut after = After::default();
    let (mut requests, running) = entered_reads(&mut reads, start, &mut after);

    reads.expire(start + TRANSFER_TIMEOUT, &mut after);
    assert!(
        std::mem::take(&mut after.cancel_worker),
        "the worker starts"
    );
    for completer in std::mem::take(&mut after.timed_out) {
        completer.complete(Err(TransferError::TimedOut));
    }
    assert_eq!(
        reads.next_cancel(),
        Some(running[0].ticket),
        "and is stuck in it"
    );

    let later = start + TRANSFER_TIMEOUT + Duration::from_secs(2);
    reads.expire(later, &mut after);
    assert!(!after.cancel_worker, "one worker at a time");
    assert_eq!(after.timed_out.len(), 2, "the later deadlines still pass");
    for completer in std::mem::take(&mut after.timed_out) {
        completer.complete(Err(TransferError::TimedOut));
    }
    for request in &mut requests[..3] {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::TimedOut))
        ));
    }

    reads.finish(running[1].ticket, later, &mut after);
    assert_eq!(
        reads.next_cancel(),
        Some(running[2].ticket),
        "an ended read is not cancelled"
    );
    assert_eq!(reads.next_cancel(), None);
    reads.expire(
        start + TRANSFER_TIMEOUT + Duration::from_secs(3),
        &mut after,
    );
    assert!(after.cancel_worker, "the next stop starts the worker again");
}

/// A panic where the watch runs user code (a waker's, as `run` stands in for
/// here) does not end the watch: the later deadline still passes, the watch
/// ends with nothing left to time, its flag is clear for the next read, and
/// the panic is raised after.
fn a_panic_in_the_watch_misses_no_deadline() {
    let reads = std::sync::Arc::new(CrossThreadMutex::new(Reads::default()));
    let start = Instant::now();
    let mut after = After::default();
    let (mut requests, _running) = entered_reads(&mut reads.lock(), start, &mut after);
    let watched = std::sync::Arc::clone(&reads);
    let ended = std::thread::spawn(move || {
        let clock = std::cell::Cell::new(start);
        let turns = std::cell::Cell::new(0_u32);
        super::watch(
            &watched,
            || clock.get(),
            |next| clock.set(next),
            |mut after| {
                for completer in std::mem::take(&mut after.timed_out) {
                    completer.complete(Err(TransferError::TimedOut));
                }
                turns.set(turns.get() + 1);
                assert!(turns.get() != 2, "a waker panics");
            },
        );
    })
    .join();
    assert!(ended.is_err(), "the panic is raised once the watch ends");
    for request in &mut requests {
        assert!(
            matches!(poll(request), Poll::Ready(Err(TransferError::TimedOut))),
            "every deadline passed, those after the panic too"
        );
    }
    let id = offer(0);
    let mut fresh = After::default();
    let reading = reads.lock().reading.keys().copied().collect::<Vec<_>>();
    for ticket in reading {
        reads.lock().finish(ticket, start, &mut fresh);
    }
    let _request = wanted(&mut reads.lock(), id, start, &mut fresh);
    assert!(fresh.watch, "the watch's flag was cleared");
}

/// A panic in one cancellation does not stop the rest, and the worker's flag
/// is clear when it ends.
fn a_panic_in_one_cancel_unblocks_the_rest() {
    let reads = CrossThreadMutex::new(Reads::default());
    let start = Instant::now();
    let mut after = After::default();
    let (_requests, running) = entered_reads(&mut reads.lock(), start, &mut after);
    reads
        .lock()
        .expire(start + TRANSFER_TIMEOUT * 2, &mut after);
    assert!(after.cancel_worker);
    let cancelled = CrossThreadMutex::new(Vec::new());
    std::thread::scope(|scope| {
        let ended = scope
            .spawn(|| {
                super::cancel_all(&reads, |ticket| {
                    cancelled.lock().push(ticket);
                    assert!(ticket != running[0].ticket, "the first cancel panics");
                });
            })
            .join();
        assert!(ended.is_err(), "the panic is raised once the worker ends");
    });
    let mut cancelled = std::mem::take(&mut *cancelled.lock());
    cancelled.sort_unstable();
    let mut expected: Vec<_> = running.iter().map(|read| read.ticket).collect();
    expected.sort_unstable();
    assert_eq!(cancelled, expected, "every read was unblocked");
    let mut again = After::default();
    let id = offer(0);
    for read in &running {
        reads.lock().finish(read.ticket, start, &mut again);
    }
    let _request = wanted(&mut reads.lock(), id, start, &mut again);
    for read in std::mem::take(&mut again.start) {
        assert!(reads.lock().begin(read.ticket));
    }
    reads
        .lock()
        .expire(start + TRANSFER_TIMEOUT * 3, &mut again);
    assert!(again.cancel_worker, "the worker's flag was cleared");
}

/// A thread that cannot start, for [`super::settle`].
fn no_thread() -> std::io::Result<()> {
    Err(std::io::Error::other("no thread"))
}

/// `MAX_TRANSFERS + 1` requests for the image of a fresh drop: the requests, and
/// what placing them left.
fn more_than_a_place_each(
    reads: &CrossThreadMutex<Reads<Job>>,
    now: Instant,
) -> (Vec<TransferRequest>, After<Job>) {
    let mut after = After::default();
    let id = offer(0);
    let requests = (0..=MAX_TRANSFERS)
        .map(|_| wanted(&mut reads.lock(), id, now, &mut after))
        .collect();
    (requests, after)
}

/// With no watch no read runs without a deadline: when the watch cannot
/// start, the reads placed are refused `SourceGone` before a thread starts
/// for any of them, the places they give back go to the waiting read, which
/// is refused the same, and the next read tries for a watch again.
fn a_watch_that_cannot_start_refuses_its_reads() {
    let reads = CrossThreadMutex::new(Reads::default());
    let now = Instant::now();
    let (mut requests, after) = more_than_a_place_each(&reads, now);
    let mut watches = 0_usize;
    let mut started = 0_usize;
    super::settle(
        &reads,
        after,
        || now,
        |job| match job {
            Spawn::Watch => {
                watches += 1;
                no_thread()
            }
            Spawn::Read(_) => {
                started += 1;
                Ok(())
            }
            Spawn::CancelWorker => Ok(()),
        },
    );
    assert_eq!(watches, 1, "the waiting read is refused with them");
    assert_eq!(started, 0, "no read starts without a deadline");
    for request in &mut requests {
        assert!(
            matches!(poll(request), Poll::Ready(Err(TransferError::SourceGone))),
            "every request is answered"
        );
    }
    assert!(reads.lock().reading.is_empty(), "every place is given back");

    let mut again = After::default();
    let id = offer(0);
    let _request = wanted(&mut reads.lock(), id, now, &mut again);
    assert!(again.watch, "the next read tries for a watch");
}

/// A read whose thread cannot start is refused `SourceGone` and gives its
/// place to the next, which is refused the same, under one watch.
fn a_read_that_cannot_start_is_refused() {
    let reads = CrossThreadMutex::new(Reads::default());
    let now = Instant::now();
    let (mut requests, after) = more_than_a_place_each(&reads, now);
    let mut watches = 0_usize;
    let mut tried = Vec::new();
    super::settle(
        &reads,
        after,
        || now,
        |job| match job {
            Spawn::Watch => {
                watches += 1;
                Ok(())
            }
            Spawn::Read(read) => {
                tried.push(read.ticket);
                no_thread()
            }
            Spawn::CancelWorker => Ok(()),
        },
    );
    assert_eq!(watches, 1);
    tried.dedup();
    assert_eq!(
        tried.len(),
        MAX_TRANSFERS + 1,
        "the waiting read was tried too"
    );
    for request in &mut requests {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::SourceGone))
        ));
    }
    assert!(reads.lock().reading.is_empty(), "every place is given back");
}

/// A cancel worker that cannot start leaves its reads blocked only until the
/// watch tries again: a watch starts though no deadline is left to time, and
/// its turn asks for the worker again and looks again `CANCEL_RETRY` later.
fn a_cancel_worker_that_cannot_start_is_tried_again() {
    let reads = CrossThreadMutex::new(Reads::default());
    let start = Instant::now();
    let mut after = After::default();
    let (mut requests, running) = entered_reads(&mut reads.lock(), start, &mut after);
    let late = start + TRANSFER_TIMEOUT * 2;
    assert_eq!(
        reads.lock().expire(late, &mut after),
        None,
        "every read is late"
    );
    let mut watches = 0_usize;
    super::settle(
        &reads,
        after,
        || late,
        |job| match job {
            Spawn::CancelWorker => no_thread(),
            Spawn::Watch => {
                watches += 1;
                Ok(())
            }
            Spawn::Read(_) => panic!("no read is placed"),
        },
    );
    for request in &mut requests {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::TimedOut))
        ));
    }
    assert_eq!(watches, 1, "a watch starts to try the worker again");

    let mut retry = After::default();
    assert_eq!(
        reads.lock().expire(late, &mut retry),
        Some(late + CANCEL_RETRY),
        "and stays while the reads are blocked"
    );
    assert!(retry.cancel_worker, "its turn asks for the worker again");
    let mut cancelled: Vec<_> = std::iter::from_fn(|| reads.lock().next_cancel()).collect();
    cancelled.sort_unstable();
    let mut expected: Vec<_> = running.iter().map(|read| read.ticket).collect();
    expected.sort_unstable();
    assert_eq!(cancelled, expected, "every blocked read is unblocked");
}

/// With no thread to be had at all, every request is still answered and
/// settling ends: the late reads time out and, once their threads end, the
/// next requests are refused.
fn with_no_thread_every_request_is_answered() {
    let reads = CrossThreadMutex::new(Reads::default());
    let start = Instant::now();
    let mut after = After::default();
    let (mut requests, running) = entered_reads(&mut reads.lock(), start, &mut after);
    let late = start + TRANSFER_TIMEOUT * 2;
    reads.lock().expire(late, &mut after);
    super::settle(&reads, after, || late, |_| no_thread());
    for request in &mut requests {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::TimedOut))
        ));
    }
    let mut ended = After::default();
    for read in &running {
        assert!(reads.lock().finish(read.ticket, late, &mut ended).is_none());
    }
    assert!(ended.is_empty());
    let (mut more, after) = more_than_a_place_each(&reads, late);
    super::settle(&reads, after, || late, |_| no_thread());
    for request in &mut more {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::SourceGone))
        ));
    }
}

/// A request waiting for a place times out within the deadline it was
/// accepted with, though the four reads ahead of it block for good, and the
/// watch stays for it after theirs have passed.
fn a_waiting_request_times_out_behind_blocked_reads() {
    let reads = CrossThreadMutex::new(Reads::default());
    let start = Instant::now();
    let mut after = After::default();
    let (mut running, _reads) = entered_reads(&mut reads.lock(), start, &mut after);
    let id = offer(0);
    let asked = start + Duration::from_secs(4);
    let mut fifth = wanted(&mut reads.lock(), id, asked, &mut after);
    assert!(after.start.is_empty(), "it waits for a place");
    let clock = std::cell::Cell::new(asked);
    let answered = std::cell::RefCell::new(None);
    super::watch(
        &reads,
        || clock.get(),
        |next| clock.set(next),
        |mut after| {
            for completer in std::mem::take(&mut after.timed_out) {
                completer.complete(Err(TransferError::TimedOut));
            }
            let mut answered = answered.borrow_mut();
            if answered.is_none()
                && let Poll::Ready(result) = poll(&mut fifth)
            {
                *answered = Some((result, clock.get()));
            }
        },
    );
    let answered = answered.into_inner();
    assert!(
        matches!(
            answered,
            Some((Err(TransferError::TimedOut), at)) if at == asked + TRANSFER_TIMEOUT
        ),
        "it times out at the deadline it was accepted with, not {answered:?}"
    );
    for request in &mut running {
        assert!(matches!(
            poll(request),
            Poll::Ready(Err(TransferError::TimedOut))
        ));
    }
    assert!(reads.lock().waiting.is_empty(), "and it is let go of");
}

/// What the threads of [`Told`] share.
#[derive(Default)]
struct Shared {
    reads: CrossThreadMutex<Reads<Job>>,
    /// The jobs whose read entered the source, and whether the ones that block
    /// were told to come back.
    entered: CrossThreadMutex<(Vec<Job>, bool)>,
    told: CrossThreadCondvar,
    /// How often requests may have been answered.
    settled: AtomicU32,
}

/// A source of real reads: `"blocks"` stays in the source until it is told to
/// come back, `"panics"` panics, and any other job answers its own text.
#[derive(Clone, Default)]
struct Told(Arc<Shared>);

impl ReadSource for Told {
    type Held = Reads<Job>;

    fn held(&self) -> &CrossThreadMutex<Reads<Job>> {
        &self.0.reads
    }

    fn read(&self, _ticket: NonZeroU64, job: Job) -> Result<TransferPayload, TransferError> {
        let mut entered = self.0.entered.lock();
        entered.0.push(job);
        assert!(job != "panics", "the source panics");
        while job == "blocks" && !entered.1 {
            self.0.told.wait(&mut entered);
        }
        Ok(TransferPayload::Text(job.to_owned()))
    }

    fn cancel(&self, _ticket: NonZeroU64) {
        self.0.entered.lock().1 = true;
        self.0.told.notify_all();
    }

    fn settled(&self) {
        self.0.settled.fetch_add(1, Ordering::Relaxed);
    }
}

/// Wait until `request` is answered, as its waker would tell.
fn answered(mut request: TransferRequest) -> Result<TransferPayload, TransferError> {
    let until = Instant::now() + TRANSFER_TIMEOUT * 2;
    loop {
        if let Poll::Ready(answer) = poll(&mut request) {
            return answer;
        }
        assert!(Instant::now() < until, "a request is never answered");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// On real threads: asking returns while the source is still inside the read,
/// each request is answered with what its own read gave, and a read whose
/// offer retires is told to come back, which gives its place to the next. A
/// read that panics answers `SourceGone` and gives its place back too. A host
/// that waits is told after each answer, when nothing is owed any more.
fn reads_run_on_threads_of_their_own() {
    let source = Told::default();
    let ask = |id: DataTransferId, job: Job| {
        let mut after = After::default();
        let request = source
            .held()
            .lock()
            .ask(id, job, Instant::now(), &mut after);
        run(&source, after);
        request
    };
    let until = Instant::now() + TRANSFER_TIMEOUT;
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        while !done() {
            assert!(Instant::now() < until, "never: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    let blocked: Vec<_> = (0..MAX_TRANSFERS)
        .map(|_| ask(offer(0), "blocks"))
        .collect();
    let next = ask(offer(1), "next");
    wait("every place is held by a read inside the source", &|| {
        source.0.entered.lock().0.len() == MAX_TRANSFERS
    });
    assert!(source.held().lock().owes(offer(1)), "the next read waits");

    let mut after = After::default();
    source.held().lock().retire(offer(0), &mut after);
    run(&source, after);
    for request in blocked {
        assert!(matches!(answered(request), Err(TransferError::SourceGone)));
    }
    assert!(matches!(
        answered(next),
        Ok(TransferPayload::Text(text)) if text == "next"
    ));

    let told = source.0.settled.load(Ordering::Relaxed);
    let panicked = ask(offer(1), "panics");
    let asked = source.0.settled.load(Ordering::Relaxed);
    assert!(asked > told, "asking may answer too");
    assert!(matches!(answered(panicked), Err(TransferError::SourceGone)));
    assert!(!source.held().lock().owes(offer(1)));
    wait("the host is told of the answer", &|| {
        source.0.settled.load(Ordering::Relaxed) > asked
    });
    assert!(matches!(
        answered(ask(offer(1), "after")),
        Ok(TransferPayload::Text(text)) if text == "after"
    ));
}

#[test]
fn drop_reads() {
    crate::table_test::run_table(
        "drop_reads",
        &[
            ("reads_wait_for_a_place", reads_wait_for_a_place),
            (
                "a_retired_offer_answers_its_reads",
                a_retired_offer_answers_its_reads,
            ),
            (
                "a_read_learns_that_nobody_waits_for_it",
                a_read_learns_that_nobody_waits_for_it,
            ),
            ("waiting_reads_are_bounded", waiting_reads_are_bounded),
            (
                "a_stalled_cancel_delays_no_deadline",
                a_stalled_cancel_delays_no_deadline,
            ),
            (
                "a_panic_in_the_watch_misses_no_deadline",
                a_panic_in_the_watch_misses_no_deadline,
            ),
            (
                "a_panic_in_one_cancel_unblocks_the_rest",
                a_panic_in_one_cancel_unblocks_the_rest,
            ),
            (
                "a_watch_that_cannot_start_refuses_its_reads",
                a_watch_that_cannot_start_refuses_its_reads,
            ),
            (
                "a_read_that_cannot_start_is_refused",
                a_read_that_cannot_start_is_refused,
            ),
            (
                "a_cancel_worker_that_cannot_start_is_tried_again",
                a_cancel_worker_that_cannot_start_is_tried_again,
            ),
            (
                "with_no_thread_every_request_is_answered",
                with_no_thread_every_request_is_answered,
            ),
            (
                "a_waiting_request_times_out_behind_blocked_reads",
                a_waiting_request_times_out_behind_blocked_reads,
            ),
            (
                "a_read_past_its_deadline_times_out",
                a_read_past_its_deadline_times_out,
            ),
            (
                "a_dropped_request_gives_up_its_read",
                a_dropped_request_gives_up_its_read,
            ),
            (
                "reads_run_on_threads_of_their_own",
                reads_run_on_threads_of_their_own,
            ),
        ],
    );
}
