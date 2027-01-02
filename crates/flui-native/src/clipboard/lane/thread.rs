//! A clipboard a thread of its own serves, for the hosts whose clipboard any
//! thread may talk to: `NSPasteboard` on macOS, `UIPasteboard` on iOS and
//! `ClipboardManager` on Android. The process has one such thread, behind the
//! queue of [`lane`](super). Win32's clipboard wants a window and tries again
//! to open, so it has a thread of its own kind.
//!
//! Off the owner thread a lazy `NSPasteboardItemDataProvider`, an
//! `NSItemProvider`, a Universal Clipboard handoff or an Android content
//! provider never stalls the UI loop, while reads, writes and conditional
//! clears keep the order they were asked in.

#![forbid(unsafe_code)]

use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardPayloadRead, ClipboardRead, ClipboardWrite,
    ClipboardWritten, capability::Resolver,
};

#[cfg(any(target_os = "macos", test))]
use super::read_and_wait;
use super::{QueuedRequest, Requests, ServedClipboard, Task, clear_before_exit, refuse, report};
use crate::host::{ExpiredClear, ExpiredEntry};

/// What serves one clipboard. Only the thread locks it, one request at a
/// time, so the lock is never contended: it is how the work reaches the thread.
type Shared = Arc<CrossThreadMutex<dyn ServedClipboard + Send>>;

/// The process's one clipboard thread's queue, `None` when the thread could not
/// be started.
///
/// The system's clipboard is one resource of the process, and AppKit does not
/// serialize two threads talking to it: two threads writing one named
/// `NSPasteboard` at once crash inside AppKit. Every [`QueuedClipboard`] therefore
/// queues here, however many clipboards the process makes. The bounds and the
/// order are the process's too: in a process with several clipboards one's burst
/// can fill the queue for another, and a clear before exit waits behind the
/// reads queued before it.
/// ADR-0097 class `process`: the static mirrors the process's clipboard
/// connection.
fn process_queue() -> Option<Requests<Shared>> {
    static QUEUE: OnceLock<Option<Requests<Shared>>> = OnceLock::new();
    QUEUE.get_or_init(start).clone()
}

/// Start a clipboard thread, which ends with the last end of its queue.
fn start() -> Option<Requests<Shared>> {
    let (requests, taken) = Requests::new();
    match std::thread::Builder::new()
        .name("flui-clipboard".to_owned())
        .spawn(move || serve(&taken))
    {
        Ok(_handle) => Some(requests),
        Err(error) => {
            tracing::error!(%error, "failed to start the clipboard thread");
            None
        }
    }
}

/// The thread's body. Everything it runs for a request, the drop of the
/// clipboard's last handle included, is contained: a thread that died would
/// answer every clipboard of the process `Gone` from then on.
fn serve(requests: &Receiver<QueuedRequest<Shared>>) {
    while let Ok(request) = requests.recv() {
        let Some((clipboard, turn)) = request.take_turn(Instant::now()) else {
            continue;
        };
        let mut failure = FirstPanic::new();
        // The lock is released before the answer runs its waker.
        let answered = turn.run(&mut *clipboard.lock(), &mut failure);
        answered.hand_over(&mut failure);
        failure.contain(|| drop(clipboard));
        report(failure);
    }
}

/// One clipboard, whose requests the process's clipboard thread serves.
pub(crate) struct QueuedClipboard {
    queue: Option<Requests<Shared>>,
    work: Shared,
}

impl QueuedClipboard {
    /// A clipboard whose requests `work` serves, in order with every other
    /// clipboard's of the process.
    pub(crate) fn new(work: impl ServedClipboard + Send + 'static) -> Self {
        Self::on(process_queue(), work)
    }

    fn on(queue: Option<Requests<Shared>>, work: impl ServedClipboard + Send + 'static) -> Self {
        Self {
            queue,
            work: Arc::new(CrossThreadMutex::new(work)),
        }
    }

    fn submit(&self, task: Task) {
        match &self.queue {
            Some(queue) => {
                queue.submit(Arc::clone(&self.work), task);
            }
            None => refuse(task, ClipboardError::Gone),
        }
    }

    pub(crate) fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.submit(Task::read_text(answer));
    }

    pub(crate) fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        self.submit(Task::read(ask, answer));
    }

    /// Read `ask` while the calling thread, never the owner's, waits for its answer.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn wait_for(&self, ask: ClipboardAsk) -> ClipboardPayloadRead {
        read_and_wait(ask, |task| self.submit(task))
    }

    pub(crate) fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        self.submit(Task::write(write, answer));
    }

    pub(crate) fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.submit(Task::clear_expired(entry, answer));
    }

    pub(crate) fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        clear_before_exit(within, |task| self.submit(task))
    }
}

#[cfg(test)]
mod tests {
    use crate::hold::hold_for;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Barrier, mpsc};

    use flui_platform::{ClipboardFormat, transfer::TransferLimits};

    use super::*;
    use crate::clipboard::lane::PayloadRead;
    use crate::clipboard::queued::MAX_QUEUED_BYTES;
    use crate::testing::clipboard::SettlingOwner;

    /// A pasteboard whose text another process renders when `gate` opens, and
    /// which notes the thread each write runs on and whether another ran at the
    /// same time.
    #[derive(Clone)]
    struct Provided {
        gate: Arc<Barrier>,
        running: Arc<AtomicUsize>,
        writes: mpsc::Sender<(std::thread::ThreadId, bool)>,
    }

    impl Provided {
        fn new() -> (Self, mpsc::Receiver<(std::thread::ThreadId, bool)>) {
            let (writes, written) = mpsc::channel();
            let provided = Self {
                gate: Arc::new(Barrier::new(2)),
                running: Arc::default(),
                writes,
            };
            (provided, written)
        }
    }

    impl ServedClipboard for Provided {
        fn read_text(&mut self) -> ClipboardRead {
            self.gate.wait();
            Ok(Some(Arc::from("rendered")))
        }

        fn read(&mut self, _: &ClipboardAsk) -> PayloadRead {
            Ok(None).into()
        }

        fn write(&mut self, _: ClipboardWrite) -> ClipboardWritten {
            let alone = self.running.fetch_add(1, Ordering::AcqRel) == 0;
            hold_for(Duration::from_millis(2));
            self.running.fetch_sub(1, Ordering::AcqRel);
            self.writes
                .send((std::thread::current().id(), alone))
                .expect("the test listens");
            Ok(())
        }

        fn clear_expired(&mut self, _: ExpiredEntry) -> ExpiredClear {
            ExpiredClear::Cleared
        }
    }

    /// The owner goes on while another process renders what it copied, and the
    /// requests made meanwhile are served after it, in order.
    #[test]
    fn a_provider_that_takes_its_time_never_holds_the_owner() {
        let (work, written) = Provided::new();
        let gate = Arc::clone(&work.gate);
        let pasteboard = QueuedClipboard::on(start(), work);
        let owner = SettlingOwner::new();
        let within = Duration::from_secs(5);

        let (mut read, answer) = owner.pending::<ClipboardRead>();
        pasteboard.read_text(answer);
        let (mut write, answer) = owner.pending::<ClipboardWritten>();
        pasteboard.write(ClipboardWrite::text("a"), answer);
        let (mut payload, answer) = owner.pending::<ClipboardPayloadRead>();
        let formats = vec![ClipboardFormat::Html];
        pasteboard.read(
            ClipboardAsk::new(formats, TransferLimits::default()),
            answer,
        );
        let (mut cleared, answer) = owner.pending::<ExpiredClear>();
        pasteboard.clear_expired(ExpiredEntry::Any, answer);
        assert!(owner.settle_within(&mut read, Duration::ZERO).is_none());
        assert!(written.try_recv().is_err(), "a write waits for its turn");

        gate.wait();
        let read = owner.settle_within(&mut read, within);
        assert_eq!(read, Some(Ok(Ok(Some(Arc::from("rendered"))))));
        assert_eq!(owner.settle_within(&mut write, within), Some(Ok(Ok(()))));
        assert_eq!(
            owner.settle_within(&mut payload, within),
            Some(Ok(Ok(None)))
        );
        assert_eq!(
            owner.settle_within(&mut cleared, within),
            Some(Ok(ExpiredClear::Cleared))
        );
        // A drop's read waits for the same thread on one of its own.
        let ask = ClipboardAsk::new(vec![ClipboardFormat::Html], TransferLimits::default());
        assert_eq!(pasteboard.wait_for(ask), Ok(None));
        assert_eq!(
            pasteboard.clear_expired_before_exit(within),
            ExpiredClear::Cleared
        );
    }

    /// Several clipboards of one process write one after another on one
    /// thread: AppKit crashes when two threads write one pasteboard at once.
    #[test]
    fn every_clipboard_of_the_process_shares_one_thread() {
        let (work, written) = Provided::new();
        let clipboards: Vec<QueuedClipboard> =
            (0..8).map(|_| QueuedClipboard::new(work.clone())).collect();
        let owner = SettlingOwner::new();
        for clipboard in clipboards.iter().chain(&clipboards) {
            let (_completion, answer) = owner.pending::<ClipboardWritten>();
            clipboard.write(ClipboardWrite::text("a"), answer);
        }
        let writes: Vec<_> = (0..16)
            .map(|_| written.recv_timeout(Duration::from_secs(5)))
            .collect::<Result<_, _>>()
            .expect("every write runs");
        assert!(writes.iter().all(|write| *write == (writes[0].0, true)));
    }

    /// A write past the byte bound that comes to an empty queue is taken:
    /// refusing it as unavailable would have the application retry it for ever.
    #[test]
    fn a_lone_write_past_the_byte_bound_reaches_the_pasteboard() {
        let (work, _written) = Provided::new();
        let pasteboard = QueuedClipboard::on(start(), work);
        let owner = SettlingOwner::new();
        let (mut written, answer) = owner.pending::<ClipboardWritten>();
        let text = "x".repeat(MAX_QUEUED_BYTES + 1);
        pasteboard.write(ClipboardWrite::text(text), answer);
        assert_eq!(
            owner.settle_within(&mut written, Duration::from_secs(5)),
            Some(Ok(Ok(())))
        );
    }
}
