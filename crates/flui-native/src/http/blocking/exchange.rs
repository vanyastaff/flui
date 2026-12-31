//! One request in flight: what its thread, its reader and the watchdog share.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard};
use flui_platform::http::{
    BodySource, Headers, HttpError, HttpRequest, HttpResponse, ResponseBody,
};

use super::kept::Era;
use super::watchdog::Watch;
use super::{Abort, CHUNKS_IN_FLIGHT, Head};

/// How often an exchange that waits for no server is looked at, at the least:
/// an idle limit shorter than this is kept this exactly.
const LOOK: Duration = Duration::from_millis(20);

/// Why an exchange stopped before its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// Nobody waits for it: its future or its body dropped.
    Left,
    /// Its deadline passed, or the server its idle limit.
    Timeout,
}

/// One request in flight.
pub(super) struct Exchange {
    state: CrossThreadMutex<State>,
    /// Signalled when the reader makes room, and when the exchange stops.
    room: CrossThreadCondvar,
    /// When the request's deadline falls; `None` past what the clock can name.
    due: Option<Instant>,
    /// How long the server may stay silent.
    idle_limit: Duration,
    /// Whether nobody waits for it: it renews a kept answer.
    is_unread: bool,
    /// When it was made, between two forgettings of what is kept.
    pub(super) era: Era,
    /// The watchdog's hold of it, given up with its last handle.
    pub(super) watch: OnceLock<Watch>,
}

#[derive(Default)]
struct State {
    /// The request, while no thread sends it.
    request: Option<HttpRequest>,
    /// Since when the server owes the next bytes.
    silent_since: Option<Instant>,
    /// The head or the failure before it, until the caller takes it.
    head: Option<Result<Head, HttpError>>,
    chunks: VecDeque<Vec<u8>>,
    /// Set once the worker reported the body's end (`Ok`) or its failure.
    ended: Option<Result<(), HttpError>>,
    stop: Option<Stop>,
    /// The caller waiting for the head, then for a chunk.
    reader: Option<Waker>,
    /// What aborts the connection, once it is open.
    abort: Option<Arc<dyn Abort>>,
    /// The kept answer whose server is asked whether it holds.
    reserve: Option<Reserve>,
}

/// An answer that is here before its server said whether it holds.
struct Reserve {
    head: Head,
    body: Vec<u8>,
    /// Whether it answers where the server does not.
    stands_in: bool,
}

impl State {
    fn is_over(&self) -> bool {
        self.stop.is_some() || self.ended.is_some()
    }

    /// Answers with the reserve for a server that does not.
    fn stand_in(&mut self) -> bool {
        let Some(reserve) = (self.reserve).take_if(|reserve| reserve.stands_in) else {
            return false;
        };
        self.answer_whole(reserve.head, reserve.body);
        true
    }

    fn answer_whole(&mut self, head: Head, body: Vec<u8>) {
        self.head = Some(Ok(head));
        if !body.is_empty() {
            self.chunks.push_back(body);
        }
        self.ended = Some(Ok(()));
    }
}

impl Exchange {
    /// The exchange of `request`, sent at `now` in `era`.
    pub(super) fn new(request: HttpRequest, now: Instant, era: Era) -> Self {
        Self {
            era,
            due: now.checked_add(request.deadline),
            idle_limit: request.idle_limit,
            state: CrossThreadMutex::new(State {
                request: Some(request),
                ..State::default()
            }),
            room: CrossThreadCondvar::default(),
            is_unread: false,
            watch: OnceLock::new(),
        }
    }

    /// The exchange of a `request` whose answer is for the disk alone, sent at `now` behind one of
    /// `era`.
    pub(super) fn unread(request: HttpRequest, now: Instant, era: Era) -> Self {
        Self {
            is_unread: true,
            ..Self::new(request, now, era)
        }
    }

    /// Whether nobody reads what it answers.
    pub(super) fn is_unread(&self) -> bool {
        self.is_unread
    }

    fn lock(&self) -> CrossThreadMutexGuard<'_, State> {
        self.state.lock()
    }

    /// Whether it stopped or ended.
    pub(super) fn is_over(&self) -> bool {
        self.lock().is_over()
    }

    /// The request, for the thread that sends it next; `None` once the
    /// exchange stopped.
    pub(super) fn take_request(&self) -> Option<HttpRequest> {
        self.lock().request.take()
    }

    /// Leaves `request` for the next thread, which sends it to another origin.
    pub(super) fn put_back(&self, request: HttpRequest) {
        let mut state = self.lock();
        if state.is_over() {
            drop(state);
            // Outside the lock, and at once: its body may be large.
            drop(request);
            return;
        }
        // The connection it came back from is done with.
        let abort = state.abort.take();
        state.request = Some(request);
        drop(state);
        drop(abort);
    }

    /// The server owes the next step from now on: to take the connection, or
    /// to send its next bytes.
    pub(super) fn listen(&self) {
        self.lock().silent_since = Some(Instant::now());
    }

    /// The server owes nothing: it answered, or the exchange sends its body or
    /// waits for its reader.
    pub(super) fn heard(&self) {
        self.lock().silent_since = None;
    }

    /// Stops the exchange with [`Stop::Timeout`] when `now` is past its
    /// deadline, or its server is silent past the idle limit; otherwise
    /// answers when to look again. `None` is never.
    pub(super) fn look(&self, now: Instant) -> Option<Instant> {
        let next = {
            let state = self.lock();
            if state.is_over() {
                return None;
            }
            let silence = match state.silent_since {
                Some(since) => since.checked_add(self.idle_limit),
                // A silence that starts from now on ends no earlier.
                None => now.checked_add(self.idle_limit.max(LOOK)),
            };
            match (self.due, silence) {
                (Some(due), Some(silence)) => due.min(silence),
                (one, other) => one.or(other)?,
            }
        };
        if next > now {
            return Some(next);
        }
        self.stop(Stop::Timeout);
        None
    }

    /// Stop the exchange for `why`, once: abort its connection and wake its
    /// reader and its worker. The first reason stays.
    pub(super) fn stop(&self, why: Stop) {
        let (abort, reader, request, reserve) = {
            let mut state = self.lock();
            if state.is_over() {
                return;
            }
            // Before the head: the reserve is gone once it arrived.
            if why == Stop::Left || !state.stand_in() {
                state.stop = Some(why);
            }
            (
                state.abort.take(),
                state.reader.take(),
                state.request.take(),
                state.reserve.take(),
            )
        };
        // Outside the lock: the abort calls into the stack, the waker into
        // whoever reads. The abort lands before the worker wakes, so the
        // worker never releases a connection the stop has not yet aborted.
        drop((request, reserve));
        if let Some(abort) = abort {
            abort.abort();
        }
        self.room.notify_all();
        if let Some(reader) = reader {
            reader.wake();
        }
    }

    /// Hand over what aborts the open connection, in place of an earlier
    /// one's; `false`, with the connection aborted, when the exchange already
    /// stopped or was answered by its reserve: nothing would end a wait for
    /// the server then.
    pub(super) fn arm(&self, abort: Arc<dyn Abort>) -> bool {
        {
            let mut state = self.lock();
            if !state.is_over() {
                let replaced = state.abort.replace(abort);
                drop(state);
                drop(replaced);
                return true;
            }
        }
        abort.abort();
        false
    }

    /// Answer the head, or the failure before it; `false` when the exchange
    /// stopped or already answered.
    pub(super) fn answer(&self, head: Result<Head, HttpError>) -> bool {
        let (reader, abort) = {
            let mut state = self.lock();
            if state.is_over() || state.head.is_some() {
                return false;
            }
            let abort = if head.is_err() {
                state.abort.take()
            } else {
                None
            };
            if head.is_ok() || !state.stand_in() {
                if head.is_err() {
                    state.ended = Some(Ok(()));
                }
                state.head = Some(head);
            }
            (state.reader.take(), abort)
        };
        drop(abort);
        if let Some(reader) = reader {
            reader.wake();
        }
        true
    }

    /// Answer `head` and all of its `body` at once.
    pub(super) fn answer_whole(&self, head: Head, body: Vec<u8>) {
        self.settle(|state| {
            state.answer_whole(head, body);
            true
        });
    }

    /// Hold an answer until its server says whether it holds; one that
    /// `stands_in` answers for a server that is not reached, or is silent.
    pub(super) fn hold_in_reserve(&self, head: Head, body: Vec<u8>, stands_in: bool) {
        let mut state = self.lock();
        if !state.is_over() {
            state.reserve = Some(Reserve {
                head,
                body,
                stands_in,
            });
        }
    }

    /// The server gives an answer of its own.
    pub(super) fn drop_the_reserve(&self) {
        let reserve = self.lock().reserve.take();
        drop(reserve);
    }

    /// The server says that the reserve holds, under `headers` where they are
    /// new.
    pub(super) fn answer_by_the_reserve(&self, headers: Option<Headers>) {
        self.settle(|state| {
            let Some(mut reserve) = state.reserve.take() else {
                return false;
            };
            if let Some(headers) = headers {
                reserve.head.headers = headers;
            }
            state.answer_whole(reserve.head, reserve.body);
            true
        });
    }

    /// Answer with the reserve in place of a server that failed; `false` where
    /// none stands in for it.
    pub(super) fn answer_for_a_server(&self) -> bool {
        self.settle(State::stand_in)
    }

    /// Ends the exchange as `answer` does, and wakes its reader; `false` where
    /// it is over, or `answer` has none.
    fn settle(&self, answer: impl FnOnce(&mut State) -> bool) -> bool {
        let (reader, abort) = {
            let mut state = self.lock();
            if state.is_over() || state.head.is_some() || !answer(&mut state) {
                return false;
            }
            (state.reader.take(), state.abort.take())
        };
        drop(abort);
        if let Some(reader) = reader {
            reader.wake();
        }
        true
    }

    /// Queue `chunk` once there is room; `false` when the exchange stopped.
    pub(super) fn push(&self, chunk: Vec<u8>) -> bool {
        let reader = {
            let mut state = self.lock();
            while state.stop.is_none() && state.chunks.len() >= CHUNKS_IN_FLIGHT {
                self.room.wait(&mut state);
            }
            if state.stop.is_some() {
                return false;
            }
            state.chunks.push_back(chunk);
            state.reader.take()
        };
        if let Some(reader) = reader {
            reader.wake();
        }
        true
    }

    /// The exchange ended, with `failure` or without. An exchange that ends
    /// before its head answers `failure` in the head's place.
    pub(super) fn finish(&self, failure: Option<HttpError>) {
        let (reader, abort, request) = {
            let mut state = self.lock();
            if state.is_over() {
                // The reader learns why from the stop itself.
                return;
            }
            state.ended = Some(failure.map_or(Ok(()), Err));
            (
                state.reader.take(),
                state.abort.take(),
                state.request.take(),
            )
        };
        drop((abort, request));
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

/// The head of a request in flight; dropping it before the head arrives
/// aborts the request.
pub(super) struct HeadFuture {
    exchange: Arc<Exchange>,
    body_limit: u64,
    answered: bool,
}

impl HeadFuture {
    pub(super) fn new(exchange: Arc<Exchange>, body_limit: u64) -> Self {
        Self {
            exchange,
            body_limit,
            answered: false,
        }
    }
}

impl Future for HeadFuture {
    type Output = Result<HttpResponse, HttpError>;

    fn poll(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        // Cloned before the lock: a waker's clone is the caller's code.
        let waker = ctx.waker().clone();
        let answer = {
            let mut state = self.exchange.lock();
            if let Some(head) = state.head.take() {
                head
            } else if state.stop.is_some() {
                Err(HttpError::Timeout)
            } else if let Some(ended) = state.ended.take() {
                // The worker left without an answer.
                state.ended = Some(Ok(()));
                Err(ended.err().unwrap_or(HttpError::Cancelled))
            } else {
                let replaced = state.reader.replace(waker);
                drop(state);
                // Outside the lock, as the clone.
                drop(replaced);
                return Poll::Pending;
            }
        };
        self.answered = true;
        Poll::Ready(answer.map(|head| {
            let body = Chunks {
                exchange: Arc::clone(&self.exchange),
            };
            HttpResponse::new(
                head.status,
                head.headers,
                ResponseBody::new(body, self.body_limit),
            )
        }))
    }
}

impl Drop for HeadFuture {
    fn drop(&mut self) {
        if !self.answered {
            self.exchange.stop(Stop::Left);
        }
    }
}

/// A response's body, read from the exchange's queue.
pub(super) struct Chunks {
    pub(super) exchange: Arc<Exchange>,
}

impl BodySource for Chunks {
    fn poll_chunk(
        self: Pin<&mut Self>,
        ctx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, HttpError>>> {
        // Cloned before the lock: a waker's clone is the caller's code.
        let waker = ctx.waker().clone();
        let (answer, replaced) = {
            let mut state = self.exchange.lock();
            if let Some(chunk) = state.chunks.pop_front() {
                (Poll::Ready(Some(Ok(chunk))), None)
            } else if let Some(ended) = state.ended.take() {
                state.ended = Some(Ok(()));
                (Poll::Ready(ended.err().map(Err)), None)
            } else if state.stop == Some(Stop::Timeout) {
                state.ended = Some(Ok(()));
                (Poll::Ready(Some(Err(HttpError::Timeout))), None)
            } else {
                (Poll::Pending, state.reader.replace(waker))
            }
        };
        if answer.is_ready() {
            self.exchange.room.notify_all();
        }
        // The waker it replaced drops outside the lock.
        drop(replaced);
        answer
    }
}

impl Drop for Chunks {
    fn drop(&mut self) {
        self.exchange.stop(Stop::Left);
    }
}
