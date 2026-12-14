//! The background pasteboard lane every Apple clipboard of the process shares
//! (`NSPasteboard` on macOS, `UIPasteboard` on iOS).
//!
//! Moving pasteboard reads and writes off the owner thread prevents a lazy
//! `NSPasteboardItemDataProvider`, `NSItemProvider`, or Universal Clipboard
//! handoff from stalling the UI loop while preserving strict FIFO ordering
//! across reads, writes, and conditional clears. One lane serves the process:
//! the pasteboard server is one resource, and two threads talking to it at
//! once crash inside AppKit.

#![forbid(unsafe_code)]

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
    mpsc::{self, SyncSender, TrySendError},
};
use std::time::Duration;

use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWrite, ClipboardWritten, capability::Resolver, transfer::data::Mime,
};

use crate::host::{ExpiredClear, ExpiredEntry, MAX_TEXT};

/// Maximum queued clipboard requests waiting on the lane, for the process.
const MAX_WAITING: usize = 64;

/// Maximum total queued write bytes before backpressure refuses new writes.
const MAX_QUEUED_BYTES: usize = MAX_TEXT;

/// Map a [`ClipboardFormat`] to its Apple Uniform Type Identifier (UTI).
#[must_use]
pub(crate) fn uti_for_format(format: &ClipboardFormat) -> &str {
    match format {
        ClipboardFormat::Text => "public.utf8-plain-text",
        ClipboardFormat::Html => "public.html",
        ClipboardFormat::Media(mime) => uti_for_mime(mime),
        _ => "",
    }
}

/// Map a [`Mime`] type to its Apple UTI, falling back to the raw MIME string
/// for application-defined custom types.
#[must_use]
pub(crate) fn uti_for_mime(mime: &Mime) -> &str {
    match mime.as_str() {
        "text/plain" => "public.utf8-plain-text",
        "text/html" => "public.html",
        "image/png" => "public.png",
        "image/jpeg" => "public.jpeg",
        "image/tiff" => "public.tiff",
        "text/uri-list" => "public.file-url",
        other => other,
    }
}

/// Platform pasteboard operations executed serially on the pasteboard lane.
pub(crate) trait ApplePasteboardOps: Send + 'static {
    fn read_text(&mut self) -> ClipboardRead;
    fn read_payload(&mut self, ask: &ClipboardAsk) -> ClipboardPayloadRead;
    fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten;
    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear;
}

enum Task {
    ReadText(Resolver<ClipboardRead>),
    ReadPayload {
        ask: ClipboardAsk,
        answer: Resolver<ClipboardPayloadRead>,
    },
    Write {
        write: ClipboardWrite,
        bytes: usize,
        answer: Resolver<ClipboardWritten>,
    },
    ClearExpired {
        entry: ExpiredEntry,
        answer: Resolver<ExpiredClear>,
    },
    ClearBeforeExit {
        reply: SyncSender<ExpiredClear>,
    },
}

/// One clipboard's state, run against a task on the lane.
trait LaneClipboard: Send + Sync {
    fn run(&self, task: Task);
}

/// A clipboard's pasteboard operations and its count of queued write bytes.
struct ClipboardState<O: ApplePasteboardOps> {
    /// Only the lane locks it, one task at a time, so the lock is never
    /// contended: it is how the clipboard's state reaches the lane's thread.
    ops: CrossThreadMutex<O>,
    queued_bytes: Arc<AtomicUsize>,
}

impl<O: ApplePasteboardOps> LaneClipboard for ClipboardState<O> {
    fn run(&self, task: Task) {
        // A write leaves the queue when it starts, so its bytes are released
        // before the pasteboard runs it, and a panic in `ops` keeps none.
        if let Task::Write { bytes, .. } = &task {
            self.queued_bytes.fetch_sub(*bytes, Ordering::AcqRel);
        }
        // The guard is released before an answer runs its waker, which is
        // code the lane does not own.
        match task {
            Task::ReadText(answer) => {
                let read = self.ops.lock().read_text();
                let _ = answer.resolve(read);
            }
            Task::ReadPayload { ask, answer } => {
                let read = self.ops.lock().read_payload(&ask);
                let _ = answer.resolve(read);
            }
            Task::Write { write, answer, .. } => {
                let written = self.ops.lock().write(write);
                let _ = answer.resolve(written);
            }
            Task::ClearExpired { entry, answer } => {
                let cleared = self.ops.lock().clear_expired(entry);
                let _ = answer.resolve(cleared);
            }
            Task::ClearBeforeExit { reply } => {
                let cleared = self.ops.lock().clear_expired(ExpiredEntry::Any);
                let _ = reply.send(cleared);
            }
        }
    }
}

/// A task queued on the lane with the clipboard it belongs to.
struct Queued {
    clipboard: Arc<dyn LaneClipboard>,
    task: Task,
}

/// The process's one pasteboard lane: a thread that runs every Apple
/// clipboard's pasteboard work in the order it was queued.
///
/// The pasteboard server is one resource of the process, and AppKit does
/// not serialize two threads talking to it: two threads writing one named
/// `NSPasteboard` at once crash inside AppKit. Every
/// [`AppleClipboardWorker`] therefore queues onto this lane, however many
/// clipboards the process makes. The bound and the order are the
/// process's too: in a process with several clipboards one's burst can
/// fill the queue for another, and a clear before exit waits behind the
/// reads queued before it.
/// ADR-0097 class `process`: the static mirrors the process's pasteboard
/// connection. `None` when the thread could not be started; every request
/// is then answered `Gone`.
fn lane() -> Option<&'static SyncSender<Queued>> {
    static LANE: OnceLock<Option<SyncSender<Queued>>> = OnceLock::new();
    LANE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Queued>(MAX_WAITING);
        let spawned = std::thread::Builder::new()
            .name("flui-pasteboard".to_owned())
            .spawn(move || {
                // Everything the lane runs for a task, the drop of the
                // clipboard's last handle and the report of a panic
                // included, is contained: a lane that died would answer
                // every clipboard of the process `Gone` from then on.
                while let Ok(queued) = rx.recv() {
                    let mut failure = FirstPanic::new();
                    failure.contain(move || {
                        let Queued { clipboard, task } = queued;
                        clipboard.run(task);
                    });
                    if let Some(payload) = failure.into_payload() {
                        discard_payload(payload);
                        let mut report = FirstPanic::new();
                        report.contain(|| tracing::error!("Apple pasteboard lane caught a panic"));
                        if let Some(payload) = report.into_payload() {
                            discard_payload(payload);
                        }
                    }
                }
            });
        match spawned {
            Ok(_handle) => Some(tx),
            Err(err) => {
                tracing::error!(error = %err, "failed to spawn the Apple pasteboard lane");
                None
            }
        }
    })
    .as_ref()
}

/// Non-blocking handle to one clipboard's work on the process's pasteboard
/// lane.
pub(crate) struct AppleClipboardWorker {
    tx: Option<&'static SyncSender<Queued>>,
    state: Arc<dyn LaneClipboard>,
    queued_bytes: Arc<AtomicUsize>,
}

impl std::fmt::Debug for AppleClipboardWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppleClipboardWorker")
            .field("alive", &self.tx.is_some())
            .finish_non_exhaustive()
    }
}

impl AppleClipboardWorker {
    /// A clipboard whose pasteboard work `ops` runs on the process's lane,
    /// in order with every other Apple clipboard's.
    pub(crate) fn new<O: ApplePasteboardOps>(ops: O) -> Self {
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        Self {
            tx: lane(),
            state: Arc::new(ClipboardState {
                ops: CrossThreadMutex::new(ops),
                queued_bytes: Arc::clone(&queued_bytes),
            }),
            queued_bytes,
        }
    }

    /// Queues `task` for this clipboard. A lane that is full or gone hands
    /// the task back with the error its answer gets.
    fn send(&self, tx: &SyncSender<Queued>, task: Task) -> Option<(ClipboardError, Task)> {
        let queued = Queued {
            clipboard: Arc::clone(&self.state),
            task,
        };
        match tx.try_send(queued) {
            Ok(()) => None,
            Err(TrySendError::Full(queued)) => Some((ClipboardError::Unavailable, queued.task)),
            Err(TrySendError::Disconnected(queued)) => Some((ClipboardError::Gone, queued.task)),
        }
    }

    /// Enqueue a plain-text read without blocking the owner thread.
    pub(crate) fn read_text(&self, answer: Resolver<ClipboardRead>) {
        let Some(tx) = &self.tx else {
            let _ = answer.resolve(Err(ClipboardError::Gone));
            return;
        };
        if let Some((code, Task::ReadText(answer))) = self.send(tx, Task::ReadText(answer)) {
            let _ = answer.resolve(Err(code));
        }
    }

    /// Enqueue a multi-format read without blocking the owner thread.
    pub(crate) fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        let Some(tx) = &self.tx else {
            let _ = answer.resolve(Err(ClipboardError::Gone));
            return;
        };
        if let Some((code, Task::ReadPayload { answer, .. })) =
            self.send(tx, Task::ReadPayload { ask, answer })
        {
            let _ = answer.resolve(Err(code));
        }
    }

    /// Enqueue a clipboard write, enforcing the queued-byte cap.
    pub(crate) fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        let Some(tx) = &self.tx else {
            let _ = answer.resolve(Err(ClipboardError::Gone));
            return;
        };
        let bytes = write_byte_len(&write);
        if !reserve_bytes(&self.queued_bytes, bytes) {
            let _ = answer.resolve(Err(ClipboardError::Unavailable));
            return;
        }
        if let Some((code, task)) = self.send(
            tx,
            Task::Write {
                write,
                bytes,
                answer,
            },
        ) {
            self.queued_bytes.fetch_sub(bytes, Ordering::AcqRel);
            if let Task::Write { answer, .. } = task {
                let _ = answer.resolve(Err(code));
            }
        }
    }

    /// Enqueue an expiring-entry conditional clear.
    pub(crate) fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        let Some(tx) = &self.tx else {
            let _ = answer.resolve(ExpiredClear::Failed(ClipboardError::Gone));
            return;
        };
        if let Some((code, Task::ClearExpired { answer, .. })) =
            self.send(tx, Task::ClearExpired { entry, answer })
        {
            let _ = answer.resolve(ExpiredClear::Failed(code));
        }
    }

    /// Wait up to `within` for the worker to clear any held expiring entry on exit.
    pub(crate) fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        let Some(tx) = &self.tx else {
            return ExpiredClear::Failed(ClipboardError::Gone);
        };
        let (reply, done) = mpsc::sync_channel(1);
        match self.send(tx, Task::ClearBeforeExit { reply }) {
            None => match done.recv_timeout(within) {
                Ok(outcome) => outcome,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ExpiredClear::Failed(ClipboardError::Timeout)
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    ExpiredClear::Failed(ClipboardError::Gone)
                }
            },
            Some((code, _task)) => ExpiredClear::Failed(code),
        }
    }
}

fn write_byte_len(write: &ClipboardWrite) -> usize {
    let extra: usize = write
        .payloads()
        .iter()
        .map(|p| usize::try_from(p.byte_len()).unwrap_or(usize::MAX))
        .fold(0usize, usize::saturating_add);
    write.as_text().len().saturating_add(extra)
}

fn reserve_bytes(queued: &AtomicUsize, bytes: usize) -> bool {
    let mut current = queued.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(bytes) else {
            return false;
        };
        if next > MAX_QUEUED_BYTES {
            return false;
        }
        match queued.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, Instant};

    use flui_platform::transfer::data::{Mime, TransferLimits, TransferPayload};

    use super::*;
    use crate::testing::clipboard::SettlingOwner;

    struct BlockingOps {
        gate: Arc<Barrier>,
        text: Option<Arc<str>>,
        html: Option<String>,
    }

    impl ApplePasteboardOps for BlockingOps {
        fn read_text(&mut self) -> ClipboardRead {
            self.gate.wait();
            Ok(self.text.clone())
        }

        fn read_payload(&mut self, ask: &ClipboardAsk) -> ClipboardPayloadRead {
            for fmt in ask.formats() {
                match fmt {
                    ClipboardFormat::Html => {
                        if let Some(html) = &self.html {
                            crate::host::admit_payload_bytes(html.len() as u64, ask.limits())?;
                            return Ok(Some(TransferPayload::Html(html.clone())));
                        }
                    }
                    ClipboardFormat::Text => {
                        if let Some(text) = &self.text {
                            crate::host::admit_payload_bytes(text.len() as u64, ask.limits())?;
                            return Ok(Some(TransferPayload::Text(text.to_string())));
                        }
                    }
                    _ => {}
                }
            }
            Ok(None)
        }

        fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten {
            let (text, extra) = write.into_parts();
            self.text = Some(Arc::from(text));
            self.html = extra.into_iter().find_map(|p| match p {
                TransferPayload::Html(h) => Some(h),
                _ => None,
            });
            Ok(())
        }

        fn clear_expired(&mut self, _entry: ExpiredEntry) -> ExpiredClear {
            ExpiredClear::NotHeld
        }
    }

    #[test]
    fn apple_clipboard_worker_never_blocks_owner_thread_on_slow_provider() {
        let gate = Arc::new(Barrier::new(2));
        let worker = AppleClipboardWorker::new(BlockingOps {
            gate: Arc::clone(&gate),
            text: Some(Arc::from("lazy-data")),
            html: Some("<b>lazy</b>".into()),
        });
        let owner = SettlingOwner::new();
        let (mut completion, answer) = owner.pending::<ClipboardRead>();

        let start = Instant::now();
        worker.read_text(answer);
        assert!(
            start.elapsed() < Duration::from_millis(50),
            "enqueueing a read must return immediately even when the pasteboard provider blocks"
        );

        // Release the simulated slow pasteboard provider.
        gate.wait();
        let read = owner
            .settle_within(&mut completion, Duration::from_secs(2))
            .expect("worker resolves after provider completes")
            .expect("not abandoned");
        assert_eq!(read.ok().flatten().as_deref(), Some("lazy-data"));

        // Rich payload read respects format order and byte cap.
        let (mut rich_done, rich_answer) = owner.pending::<ClipboardPayloadRead>();
        let ask = ClipboardAsk::new(
            vec![ClipboardFormat::Html, ClipboardFormat::Text],
            TransferLimits::default(),
        );
        worker.read(ask, rich_answer);
        let payload = owner
            .settle_within(&mut rich_done, Duration::from_secs(2))
            .expect("rich read settles")
            .expect("not abandoned");
        assert_eq!(
            payload,
            Ok(Some(TransferPayload::Html("<b>lazy</b>".into())))
        );

        let (mut capped_done, capped_answer) = owner.pending::<ClipboardPayloadRead>();
        let tiny_ask = ClipboardAsk::new(
            vec![ClipboardFormat::Html],
            TransferLimits::default().with_max_bytes(4),
        );
        worker.read(tiny_ask, capped_answer);
        let capped = owner
            .settle_within(&mut capped_done, Duration::from_secs(2))
            .expect("capped read settles")
            .expect("not abandoned");
        assert_eq!(capped, Err(ClipboardError::TooLarge));

        // Write, clear_expired, and clear_expired_before_exit execute in FIFO
        // order off the owner thread.
        let (mut written_done, written_answer) = owner.pending::<ClipboardWritten>();
        worker.write(
            ClipboardWrite::text("updated").with(TransferPayload::Html("<i>ok</i>".into())),
            written_answer,
        );
        let written = owner
            .settle_within(&mut written_done, Duration::from_secs(2))
            .expect("write settles")
            .expect("not abandoned");
        assert_eq!(written, Ok(()));

        let (mut cleared_done, cleared_answer) = owner.pending::<ExpiredClear>();
        worker.clear_expired(ExpiredEntry::Any, cleared_answer);
        let cleared = owner
            .settle_within(&mut cleared_done, Duration::from_secs(2))
            .expect("clear settles")
            .expect("not abandoned");
        assert_eq!(cleared, ExpiredClear::NotHeld);

        assert_eq!(
            worker.clear_expired_before_exit(Duration::from_secs(2)),
            ExpiredClear::NotHeld
        );
    }

    /// Pasteboard operations that note the thread each runs on and whether
    /// another was running at the same time.
    struct LaneProbeOps {
        running: Arc<AtomicUsize>,
        overlapped: Arc<AtomicUsize>,
        threads: Arc<CrossThreadMutex<Vec<std::thread::ThreadId>>>,
    }

    impl ApplePasteboardOps for LaneProbeOps {
        fn read_text(&mut self) -> ClipboardRead {
            Ok(None)
        }

        fn read_payload(&mut self, _ask: &ClipboardAsk) -> ClipboardPayloadRead {
            Ok(None)
        }

        fn write(&mut self, _write: ClipboardWrite) -> ClipboardWritten {
            if self.running.fetch_add(1, Ordering::AcqRel) > 0 {
                self.overlapped.fetch_add(1, Ordering::AcqRel);
            }
            self.threads.lock().push(std::thread::current().id());
            std::thread::sleep(Duration::from_millis(2));
            self.running.fetch_sub(1, Ordering::AcqRel);
            Ok(())
        }

        fn clear_expired(&mut self, _entry: ExpiredEntry) -> ExpiredClear {
            ExpiredClear::NotHeld
        }
    }

    /// Pasteboard operations whose first write panics.
    struct FirstWritePanics {
        written: usize,
    }

    impl ApplePasteboardOps for FirstWritePanics {
        fn read_text(&mut self) -> ClipboardRead {
            Ok(None)
        }

        fn read_payload(&mut self, _ask: &ClipboardAsk) -> ClipboardPayloadRead {
            Ok(None)
        }

        fn write(&mut self, _write: ClipboardWrite) -> ClipboardWritten {
            self.written += 1;
            assert!(self.written > 1, "the pasteboard refused the first write");
            Ok(())
        }

        fn clear_expired(&mut self, _entry: ExpiredEntry) -> ExpiredClear {
            ExpiredClear::NotHeld
        }
    }

    /// A write whose pasteboard call panicked keeps none of the clipboard's
    /// byte budget: the next write of the whole budget is still accepted.
    #[test]
    fn a_write_that_panicked_releases_its_queued_bytes() {
        let worker = AppleClipboardWorker::new(FirstWritePanics { written: 0 });
        let owner = SettlingOwner::new();
        let full = "x".repeat(MAX_QUEUED_BYTES);
        let (mut first, answer) = owner.pending::<ClipboardWritten>();
        worker.write(ClipboardWrite::text(full.clone()), answer);
        assert!(
            owner
                .settle_within(&mut first, Duration::from_secs(5))
                .expect("the panicked write settles")
                .is_err(),
            "a write whose pasteboard call panicked is abandoned"
        );
        let (mut second, answer) = owner.pending::<ClipboardWritten>();
        worker.write(ClipboardWrite::text(full), answer);
        assert_eq!(
            owner
                .settle_within(&mut second, Duration::from_secs(5))
                .expect("the second write settles")
                .expect("not abandoned"),
            Ok(()),
            "the budget the panicked write held is free again"
        );
    }

    /// Several clipboards of one process write one after another on one
    /// thread: AppKit crashes when two threads write one pasteboard at once.
    #[test]
    fn every_apple_clipboard_of_the_process_shares_one_pasteboard_lane() {
        let running = Arc::new(AtomicUsize::new(0));
        let overlapped = Arc::new(AtomicUsize::new(0));
        let threads = Arc::new(CrossThreadMutex::new(Vec::new()));
        let workers: Vec<AppleClipboardWorker> = (0..8)
            .map(|_| {
                AppleClipboardWorker::new(LaneProbeOps {
                    running: Arc::clone(&running),
                    overlapped: Arc::clone(&overlapped),
                    threads: Arc::clone(&threads),
                })
            })
            .collect();
        let owner = SettlingOwner::new();
        let mut pending = Vec::new();
        for (index, worker) in workers.iter().enumerate() {
            for write in 0..3 {
                let (completion, answer) = owner.pending::<ClipboardWritten>();
                worker.write(ClipboardWrite::text(format!("{index}-{write}")), answer);
                pending.push(completion);
            }
        }
        for mut completion in pending {
            let written = owner
                .settle_within(&mut completion, Duration::from_secs(5))
                .expect("every write settles")
                .expect("not abandoned");
            assert_eq!(written, Ok(()));
        }
        let threads = threads.lock();
        assert_eq!(threads.len(), 24, "every write ran");
        assert!(
            threads.iter().all(|thread| *thread == threads[0]),
            "every clipboard's writes ran on one thread: {threads:?}"
        );
        assert_eq!(
            overlapped.load(Ordering::Acquire),
            0,
            "no two writes ran at once"
        );
    }

    #[test]
    fn apple_uti_mapping_covers_standard_and_custom_mime() {
        assert_eq!(
            uti_for_format(&ClipboardFormat::Text),
            "public.utf8-plain-text"
        );
        assert_eq!(uti_for_format(&ClipboardFormat::Html), "public.html");
        let png = Mime::new("image/png");
        assert_eq!(uti_for_format(&ClipboardFormat::Media(png)), "public.png");
        let custom = Mime::new("application/x-flui-node");
        assert_eq!(
            uti_for_format(&ClipboardFormat::Media(custom)),
            "application/x-flui-node"
        );
    }
}
