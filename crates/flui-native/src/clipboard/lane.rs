//! The queue of a clipboard that a thread of its own serves (ADR-0337): Win32's,
//! the Apple hosts' and Android's, whose calls can wait for another process.
//!
//! The owner thread only queues, and never waits: a [`Task`] is what it asks of
//! the clipboard together with whom the answer is owed to. The queue is bounded
//! twice, by [`MAX_WAITING`] requests and by
//! [`MAX_QUEUED_BYTES`](super::queued::MAX_QUEUED_BYTES) of writes, and a
//! request past either is refused [`ClipboardError::Unavailable`] at once. One
//! that waited past [`LONGEST_QUEUED`] for its turn is refused
//! [`ClipboardError::Timeout`] without an attempt, one whose work panicked is
//! answered `Unavailable`, and one the thread can no longer serve answers
//! [`ClipboardError::Gone`], so no request is left without a typed answer.
//!
//! The thread is the host's: it takes a [`QueuedRequest`] request, runs it against the
//! clipboard ([`QueuedRequest::run`]), lets go of the clipboard, and only then gives
//! the answer ([`FinishedTask::hand_over`]), which runs a waker the host does not
//! own.

#![forbid(unsafe_code)]

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_platform::capability::Resolver;
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardPayloadRead, ClipboardRead, ClipboardWrite,
    ClipboardWritten,
};

use super::queued::{QueuedBytes, Reservation};
use crate::host::{ExpiredClear, ExpiredEntry};

#[cfg(any(
    apple_host,
    target_os = "android",
    all(test, not(target_arch = "wasm32"))
))]
pub(crate) mod thread;

/// The most requests waiting for the clipboard's thread at once. The handles of
/// a UI runtime share one read in flight, so only writes and many runtimes
/// reach it.
pub(crate) const MAX_WAITING: usize = 64;

/// The longest a request waits for its turn before it is refused `Timeout`. It
/// bounds the wait for a request's turn, not its answer: a request whose turn
/// comes just inside it still makes its own call to the system, which a late or
/// hung owner can keep (thirty seconds at most on Win32).
pub(crate) const LONGEST_QUEUED: Duration = Duration::from_secs(40);

/// What the clipboard's thread does with the clipboard at a request's turn.
pub(crate) trait ServedClipboard {
    fn read_text(&mut self) -> ClipboardRead;
    fn read(&mut self, ask: &ClipboardAsk) -> PayloadRead;
    fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten;
    /// Empty the clipboard if it still holds this expiring entry.
    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear;
}

/// What a read by format came to at its turn.
pub(crate) enum PayloadRead {
    /// Its answer.
    Found(ClipboardPayloadRead),
    /// Another application is still to give it: a thread of its own waits for
    /// that, and answers whom it is told of here. The clipboard's thread goes
    /// on to the next request meanwhile.
    #[cfg(any(target_os = "android", test))]
    Elsewhere(SyncSender<PendingReply<ClipboardPayloadRead>>),
}

impl From<ClipboardPayloadRead> for PayloadRead {
    fn from(read: ClipboardPayloadRead) -> Self {
        Self::Found(read)
    }
}

impl Answer for PayloadRead {
    fn refused(error: ClipboardError) -> Self {
        Self::Found(Err(error))
    }
}

/// An answer that can say why there is none.
pub(crate) trait Answer: Sized + 'static {
    fn refused(error: ClipboardError) -> Self;
}

impl<T: 'static> Answer for Result<T, ClipboardError> {
    fn refused(error: ClipboardError) -> Self {
        Err(error)
    }
}

impl Answer for ExpiredClear {
    fn refused(error: ClipboardError) -> Self {
        Self::Failed(error)
    }
}

/// Whom an answer goes to.
enum Asker<A> {
    /// A completion, which settles at its owner's next turn.
    Completion(Resolver<A>),
    /// A thread that waits: the owner's at the loop's end, or a drop's read.
    Waiter(SyncSender<A>),
}

/// An answer owed until it is given. Dropped ungiven (the thread ended with the
/// request in its queue or at its turn) it is [`ClipboardError::Gone`].
pub(crate) struct PendingReply<A: Answer>(Option<Asker<A>>);

impl<A: Answer> PendingReply<A> {
    fn to(resolver: Resolver<A>) -> Self {
        Self(Some(Asker::Completion(resolver)))
    }

    /// An answer owed to the receiver returned.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn to_waiter() -> (Self, Receiver<A>) {
        let (waiter, answered) = mpsc::sync_channel(1);
        (Self(Some(Asker::Waiter(waiter))), answered)
    }

    /// Give the answer. A retired owner, or a loop's end that stopped waiting,
    /// has nobody left to take it.
    pub(crate) fn give(&mut self, answer: A) {
        match self.0.take() {
            Some(Asker::Completion(resolver)) => drop(resolver.resolve(answer)),
            Some(Asker::Waiter(waiter)) => drop(waiter.try_send(answer)),
            None => {}
        }
    }
}

impl<A: Answer> Drop for PendingReply<A> {
    fn drop(&mut self) {
        if self.0.is_some() {
            self.give(A::refused(ClipboardError::Gone));
        }
    }
}

/// What a request asks of the clipboard, and the answer it is owed.
pub(crate) enum Task {
    ReadText(PendingReply<ClipboardRead>),
    Read(ClipboardAsk, PendingReply<ClipboardPayloadRead>),
    Write(ClipboardWrite, PendingReply<ClipboardWritten>),
    ClearExpired(ExpiredEntry, PendingReply<ExpiredClear>),
    /// A test's look at the clipboard while the thread holds it open, which
    /// answers nobody.
    #[cfg(all(windows, test))]
    Look(Box<dyn FnOnce() + Send>),
}

impl Task {
    pub(crate) fn read_text(answer: Resolver<ClipboardRead>) -> Self {
        Self::ReadText(PendingReply::to(answer))
    }

    pub(crate) fn read(ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) -> Self {
        Self::Read(ask, PendingReply::to(answer))
    }

    pub(crate) fn write(write: ClipboardWrite, answer: Resolver<ClipboardWritten>) -> Self {
        Self::Write(write, PendingReply::to(answer))
    }

    pub(crate) fn clear_expired(entry: ExpiredEntry, answer: Resolver<ExpiredClear>) -> Self {
        Self::ClearExpired(entry, PendingReply::to(answer))
    }

    /// Answer `error` in place of doing the task.
    pub(crate) fn refuse(self, error: ClipboardError) {
        match self {
            Self::ReadText(mut pending_reply) => pending_reply.give(ClipboardRead::refused(error)),
            Self::Read(_, mut pending_reply) => {
                pending_reply.give(ClipboardPayloadRead::refused(error));
            }
            Self::Write(_, mut pending_reply) => {
                pending_reply.give(ClipboardWritten::refused(error));
            }
            Self::ClearExpired(_, mut pending_reply) => {
                pending_reply.give(ExpiredClear::refused(error));
            }
            #[cfg(all(windows, test))]
            Self::Look(_) => {}
        }
    }

    /// Do the task on `clipboard`. A panic of the work is `failure`'s, and the
    /// answer is then `Unavailable`.
    fn run(self, clipboard: &mut dyn ServedClipboard, failure: &mut FirstPanic) -> FinishedTask {
        match self {
            Self::ReadText(pending_reply) => {
                FinishedTask::ReadText(pending_reply, found(failure, || clipboard.read_text()))
            }
            Self::Read(ask, pending_reply) => {
                FinishedTask::Read(pending_reply, found(failure, || clipboard.read(&ask)))
            }
            Self::Write(write, pending_reply) => {
                FinishedTask::Written(pending_reply, found(failure, || clipboard.write(write)))
            }
            Self::ClearExpired(entry, pending_reply) => FinishedTask::Cleared(
                pending_reply,
                found(failure, || clipboard.clear_expired(entry)),
            ),
            #[cfg(all(windows, test))]
            Self::Look(look) => {
                failure.contain(look);
                FinishedTask::Nobody
            }
        }
    }
}

/// What `work` found, or `Unavailable` where it panicked.
fn found<A: Answer>(failure: &mut FirstPanic, work: impl FnOnce() -> A) -> A {
    failure
        .contain(work)
        .unwrap_or_else(|| A::refused(ClipboardError::Unavailable))
}

/// A task done, its answer not yet given.
#[must_use = "the request is answered `Gone` unless the answer is handed over"]
pub(crate) enum FinishedTask {
    ReadText(PendingReply<ClipboardRead>, ClipboardRead),
    Read(PendingReply<ClipboardPayloadRead>, PayloadRead),
    Written(PendingReply<ClipboardWritten>, ClipboardWritten),
    Cleared(PendingReply<ExpiredClear>, ExpiredClear),
    #[cfg(all(windows, test))]
    Nobody,
}

impl FinishedTask {
    /// Give the answer, once the clipboard is let go of: a waker of the
    /// application's may run here, and its panic is `failure`'s.
    pub(crate) fn hand_over(self, failure: &mut FirstPanic) {
        failure.contain(|| match self {
            Self::ReadText(mut pending_reply, read) => pending_reply.give(read),
            Self::Read(mut pending_reply, PayloadRead::Found(read)) => pending_reply.give(read),
            #[cfg(any(target_os = "android", test))]
            Self::Read(pending_reply, PayloadRead::Elsewhere(reader)) => {
                // A reader that ended answers `Gone` as the send hands back
                // what is owed.
                drop(reader.send(pending_reply));
            }
            Self::Written(mut pending_reply, written) => pending_reply.give(written),
            Self::Cleared(mut pending_reply, cleared) => pending_reply.give(cleared),
            #[cfg(all(windows, test))]
            Self::Nobody => {}
        });
    }
}

/// One request waiting for its turn, for the clipboard `C` names where the
/// thread serves several.
pub(crate) struct QueuedRequest<C = ()> {
    clipboard: C,
    task: Task,
    accepted: Instant,
    /// The bytes a write holds in the queue.
    reserved: Option<Reservation>,
}

impl<C> QueuedRequest<C> {
    /// The request's turn came at `now`: its clipboard and what is asked of it,
    /// or `None` where it waited past [`LONGEST_QUEUED`] and is refused. Its
    /// turn consumes the request, so the wait is measured once, however long
    /// the clipboard then takes to open.
    pub(crate) fn take_turn(self, now: Instant) -> Option<(C, Turn)> {
        let Self {
            clipboard,
            task,
            accepted,
            reserved,
        } = self;
        let turn = Turn { task, reserved };
        if now.saturating_duration_since(accepted) <= LONGEST_QUEUED {
            return Some((clipboard, turn));
        }
        turn.refuse(
            ClipboardError::Timeout,
            "a clipboard request waited its whole bound for its turn",
        );
        None
    }
}

/// One request at its turn, on the clipboard's thread.
pub(crate) struct Turn {
    task: Task,
    reserved: Option<Reservation>,
}

impl Turn {
    /// Do the request on `clipboard`. A write leaves the queue here, and its
    /// bytes are the next one's to hold. A panic of the work is `failure`'s.
    pub(crate) fn run(
        self,
        clipboard: &mut dyn ServedClipboard,
        failure: &mut FirstPanic,
    ) -> FinishedTask {
        drop(self.reserved);
        self.task.run(clipboard, failure)
    }

    /// Answer `error` without an attempt, or after the last, and say why.
    pub(crate) fn refuse(self, error: ClipboardError, why: &'static str) {
        let mut failure = FirstPanic::new();
        failure.contain(|| self.task.refuse(error));
        failure.contain(|| tracing::warn!(?error, "{why}"));
        report(failure);
    }
}

/// Where the owner thread queues what it asks of the clipboard.
#[derive(Clone)]
pub(crate) struct Requests<C = ()> {
    queue: SyncSender<QueuedRequest<C>>,
    /// The bytes of the writes in the queue.
    bytes: QueuedBytes,
}

impl<C> Requests<C> {
    /// A queue and the end the clipboard's thread takes from. Once either is
    /// gone, what is in the queue and what is asked next answer `Gone`.
    pub(crate) fn new() -> (Self, Receiver<QueuedRequest<C>>) {
        let (queue, requests) = mpsc::sync_channel(MAX_WAITING);
        let bytes = QueuedBytes::default();
        (Self { queue, bytes }, requests)
    }

    /// Queue `task` for `clipboard`, or refuse it at once where the queue is
    /// full or its thread is gone: whether the thread has it to do.
    pub(crate) fn submit(&self, clipboard: C, task: Task) -> bool {
        self.submit_accepted_at(clipboard, task, Instant::now())
    }

    /// [`submit`](Self::submit), the wait for its turn counted from `accepted`.
    pub(crate) fn submit_accepted_at(&self, clipboard: C, task: Task, accepted: Instant) -> bool {
        let reserved = match &task {
            Task::Write(write, _) => {
                let Some(reserved) = self.bytes.reserve(write) else {
                    refuse(task, ClipboardError::Unavailable);
                    return false;
                };
                Some(reserved)
            }
            _ => None,
        };
        let (request, error) = match self.queue.try_send(QueuedRequest {
            clipboard,
            task,
            accepted,
            reserved,
        }) {
            Ok(()) => return true,
            Err(TrySendError::Full(request)) => (request, ClipboardError::Unavailable),
            Err(TrySendError::Disconnected(request)) => (request, ClipboardError::Gone),
        };
        refuse(request.task, error);
        false
    }
}

/// Refuse a request on the thread that made it, which hears of it at its next
/// turn: [`ClipboardError::Gone`] where the clipboard's thread never started.
pub(crate) fn refuse(task: Task, error: ClipboardError) {
    task.refuse(error);
    tracing::warn!(
        ?error,
        "a clipboard request was refused: the clipboard's thread cannot take it"
    );
}

/// Clear the expiring entry the clipboard may hold, asked through `submit`, and
/// wait up to `within` for it: the clipboard's thread ends with the process, and
/// what is left on the system's clipboard outlives it.
pub(crate) fn clear_before_exit(within: Duration, submit: impl FnOnce(Task)) -> ExpiredClear {
    let (waiter, answered) = mpsc::sync_channel(1);
    submit(Task::ClearExpired(
        ExpiredEntry::Any,
        PendingReply(Some(Asker::Waiter(waiter))),
    ));
    answered
        .recv_timeout(within)
        .unwrap_or(ExpiredClear::Failed(ClipboardError::Timeout))
}

/// Read `ask`, asked through `submit`, and wait for the answer, which every accepted request is
/// owed ([`PendingReply`]): not for the owner thread, since the clipboard's owner may take its
/// time.
#[cfg(any(target_os = "macos", all(test, not(target_arch = "wasm32"))))]
pub(crate) fn read_and_wait(ask: ClipboardAsk, submit: impl FnOnce(Task)) -> ClipboardPayloadRead {
    let (pending_reply, answered) = PendingReply::to_waiter();
    submit(Task::Read(ask, pending_reply));
    answered.recv().unwrap_or(Err(ClipboardError::Gone))
}

/// Report the first panic `failure` holds and discard it: nobody on a
/// clipboard's thread resumes it. The report is a `tracing` event, user code
/// too, so a panic it raises is discarded with its payload.
pub(crate) fn report(failure: FirstPanic) {
    let Some(payload) = failure.into_payload() else {
        return;
    };
    discard_payload(payload);
    let mut reporting = FirstPanic::new();
    reporting.contain(|| tracing::error!("a clipboard request panicked on the clipboard's thread"));
    if let Some(payload) = reporting.into_payload() {
        discard_payload(payload);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;

    use flui_platform::transfer::TransferLimits;

    use super::super::queued::MAX_QUEUED_BYTES;
    use super::*;
    use crate::testing::clipboard::SettlingOwner;

    /// A clipboard that holds a text, and panics when a write says so.
    #[derive(Default)]
    struct TextClipboard(Option<Arc<str>>);

    impl ServedClipboard for TextClipboard {
        fn read_text(&mut self) -> ClipboardRead {
            Ok(self.0.clone())
        }

        fn read(&mut self, _: &ClipboardAsk) -> PayloadRead {
            Ok(None).into()
        }

        fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten {
            assert_ne!(write.as_text(), "panic", "the clipboard refused a write");
            self.0 = Some(Arc::from(write.into_text()));
            Ok(())
        }

        fn clear_expired(&mut self, _: ExpiredEntry) -> ExpiredClear {
            self.0 = None;
            ExpiredClear::Cleared
        }
    }

    /// Serve what is in the queue as of `now`, as a clipboard's thread does.
    fn serve(
        requests: &Receiver<QueuedRequest>,
        clipboard: &mut TextClipboard,
        now: Instant,
    ) -> usize {
        let served = Cell::new(0);
        while let Ok(request) = requests.try_recv() {
            let Some(((), turn)) = request.take_turn(now) else {
                continue;
            };
            let mut failure = FirstPanic::new();
            turn.run(clipboard, &mut failure).hand_over(&mut failure);
            report(failure);
            served.set(served.get() + 1);
        }
        served.get()
    }

    /// Every kind of request, refused or lost with the thread, has the answer
    /// that says so.
    #[test]
    fn a_request_nobody_serves_has_a_typed_answer() {
        let owner = SettlingOwner::new();
        let ask = || ClipboardAsk::new(Vec::new(), TransferLimits::default());
        // (case, what becomes of the request, the error answered)
        type Fate = fn(Task);
        let fates: [(&str, Fate, ClipboardError); 3] = [
            ("dropped at its turn", drop, ClipboardError::Gone),
            (
                "queued as the thread ends",
                |task| {
                    let (requests, taken) = Requests::new();
                    assert!(requests.submit((), task), "the queue took it");
                    drop(taken);
                },
                ClipboardError::Gone,
            ),
            (
                "asked after the thread ended",
                |task| {
                    let (requests, taken) = Requests::new();
                    drop(taken);
                    assert!(!requests.submit((), task), "nobody is there to take it");
                },
                ClipboardError::Gone,
            ),
        ];
        for (case, fate, error) in fates {
            let (mut text, answer) = owner.pending();
            fate(Task::read_text(answer));
            let (mut payload, answer) = owner.pending();
            fate(Task::read(ask(), answer));
            let (mut written, answer) = owner.pending();
            fate(Task::write(ClipboardWrite::text("a"), answer));
            let (mut cleared, answer) = owner.pending();
            fate(Task::clear_expired(ExpiredEntry::Any, answer));
            let now = Duration::ZERO;
            assert_eq!(
                owner.settle_within(&mut text, now),
                Some(Ok(Err(error))),
                "{case}"
            );
            assert_eq!(
                owner.settle_within(&mut payload, now),
                Some(Ok(Err(error))),
                "{case}"
            );
            assert_eq!(
                owner.settle_within(&mut written, now),
                Some(Ok(Err(error))),
                "{case}"
            );
            assert_eq!(
                owner.settle_within(&mut cleared, now),
                Some(Ok(ExpiredClear::Failed(error))),
                "{case}"
            );
            assert_eq!(
                clear_before_exit(Duration::from_secs(5), fate),
                ExpiredClear::Failed(error),
                "{case}: a waiter hears of it without waiting"
            );
        }
    }

    /// A request is refused past either bound of the queue, and taken again
    /// once the queue moves.
    #[test]
    fn a_full_queue_refuses_until_it_moves() {
        let owner = SettlingOwner::new();
        let (requests, taken) = Requests::new();
        let mut clipboard = TextClipboard::default();
        let ask = |text: String| {
            let (mut written, answer) = owner.pending::<ClipboardWritten>();
            let queued = requests.submit((), Task::write(ClipboardWrite::text(text), answer));
            let refusal = owner.settle_within(&mut written, Duration::ZERO);
            assert_eq!(refusal.is_none(), queued, "a request is queued or answered");
            refusal
        };
        let unavailable = Some(Ok(Err(ClipboardError::Unavailable)));

        for _ in 0..MAX_WAITING {
            assert_eq!(ask("a".to_owned()), None);
        }
        assert_eq!(ask("a".to_owned()), unavailable, "one more request");
        assert_eq!(serve(&taken, &mut clipboard, Instant::now()), MAX_WAITING);

        assert_eq!(ask("a".repeat(MAX_QUEUED_BYTES)), None);
        assert_eq!(ask("a".to_owned()), unavailable, "one more byte");
        assert_eq!(serve(&taken, &mut clipboard, Instant::now()), 1);
        assert_eq!(ask("a".to_owned()), None);
    }

    /// A request that waited past the bound for its turn is refused without an
    /// attempt; one whose turn comes at the bound is served.
    #[test]
    fn a_request_waits_for_its_turn_up_to_a_bound() {
        let owner = SettlingOwner::new();
        let (requests, taken) = Requests::new();
        let mut clipboard = TextClipboard::default();
        let accepted = Instant::now();
        for (waited, answered) in [
            (LONGEST_QUEUED, Ok(())),
            (
                LONGEST_QUEUED + Duration::from_millis(1),
                Err(ClipboardError::Timeout),
            ),
        ] {
            let (mut written, answer) = owner.pending::<ClipboardWritten>();
            let text = format!("{waited:?}");
            let task = Task::write(ClipboardWrite::text(text.clone()), answer);
            assert!(requests.submit_accepted_at((), task, accepted));
            serve(&taken, &mut clipboard, accepted + waited);
            assert_eq!(
                owner.settle_within(&mut written, Duration::ZERO),
                Some(Ok(answered)),
                "{text}"
            );
            assert_eq!(clipboard.0.as_deref() == Some(&*text), answered.is_ok());
        }
    }

    /// Work that panics is answered, gives its place and its bytes back, and
    /// leaves the thread to serve the next request.
    #[test]
    fn a_request_whose_work_panics_is_answered_and_the_next_is_served() {
        let owner = SettlingOwner::new();
        let (requests, taken) = Requests::new();
        let mut clipboard = TextClipboard::default();
        for (text, answered) in [
            ("panic", Err(ClipboardError::Unavailable)),
            ("next", Ok(())),
        ] {
            let (mut written, answer) = owner.pending::<ClipboardWritten>();
            assert!(requests.submit((), Task::write(ClipboardWrite::text(text), answer)));
            assert_eq!(serve(&taken, &mut clipboard, Instant::now()), 1);
            assert_eq!(
                owner.settle_within(&mut written, Duration::ZERO),
                Some(Ok(answered)),
                "{text}"
            );
            assert_eq!(requests.bytes.held(), 0, "{text}");
        }
        assert_eq!(clipboard.0.as_deref(), Some("next"));
    }
}
