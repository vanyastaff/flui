//! Dedicated background worker thread for Apple clipboards (`NSPasteboard` on
//! macOS, `UIPasteboard` on iOS).
//!
//! Moving pasteboard reads and writes off the owner thread prevents a lazy
//! `NSPasteboardItemDataProvider`, `NSItemProvider`, or Universal Clipboard
//! handoff from stalling the UI loop while preserving strict FIFO ordering
//! across reads, writes, and conditional clears.

#![forbid(unsafe_code)]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc::{self, SyncSender, TrySendError},
};
use std::time::Duration;

use flui_foundation::panic::discard_payload;
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardPayloadRead, ClipboardRead,
    ClipboardWrite, ClipboardWritten, capability::Resolver, transfer::data::Mime,
};

use crate::host::{ExpiredClear, ExpiredEntry, MAX_TEXT};

/// Maximum queued clipboard requests waiting on the worker thread.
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

/// Platform pasteboard operations executed serially on the background worker
/// thread.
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

/// Non-blocking handle to the Apple clipboard worker thread.
pub(crate) struct AppleClipboardWorker {
    tx: Option<SyncSender<Task>>,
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
    /// Spawn a dedicated serial worker thread running `ops`.
    pub(crate) fn spawn<O: ApplePasteboardOps>(thread_name: &str, mut ops: O) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Task>(MAX_WAITING);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let worker_bytes = Arc::clone(&queued_bytes);
        let spawned = std::thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                while let Ok(task) = rx.recv() {
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match task {
                            Task::ReadText(answer) => {
                                let _ = answer.resolve(ops.read_text());
                            }
                            Task::ReadPayload { ask, answer } => {
                                let _ = answer.resolve(ops.read_payload(&ask));
                            }
                            Task::Write {
                                write,
                                bytes,
                                answer,
                            } => {
                                let outcome = ops.write(write);
                                worker_bytes.fetch_sub(bytes, Ordering::AcqRel);
                                let _ = answer.resolve(outcome);
                            }
                            Task::ClearExpired { entry, answer } => {
                                let _ = answer.resolve(ops.clear_expired(entry));
                            }
                            Task::ClearBeforeExit { reply } => {
                                let _ = reply.send(ops.clear_expired(ExpiredEntry::Any));
                            }
                        }));
                    if let Err(payload) = result {
                        tracing::error!("Apple clipboard worker caught a panic");
                        discard_payload(payload);
                    }
                }
            });
        let tx = match spawned {
            Ok(_handle) => Some(tx),
            Err(err) => {
                tracing::error!(error = %err, "failed to spawn Apple clipboard worker thread");
                None
            }
        };
        Self { tx, queued_bytes }
    }

    /// Enqueue a plain-text read without blocking the owner thread.
    pub(crate) fn read_text(&self, answer: Resolver<ClipboardRead>) {
        let Some(tx) = &self.tx else {
            let _ = answer.resolve(Err(ClipboardError::Gone));
            return;
        };
        if let Err(err) = tx.try_send(Task::ReadText(answer)) {
            let (code, task) = split_send_err(err);
            if let Task::ReadText(answer) = task {
                let _ = answer.resolve(Err(code));
            }
        }
    }

    /// Enqueue a multi-format read without blocking the owner thread.
    pub(crate) fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        let Some(tx) = &self.tx else {
            let _ = answer.resolve(Err(ClipboardError::Gone));
            return;
        };
        if let Err(err) = tx.try_send(Task::ReadPayload { ask, answer }) {
            let (code, task) = split_send_err(err);
            if let Task::ReadPayload { answer, .. } = task {
                let _ = answer.resolve(Err(code));
            }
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
        if let Err(err) = tx.try_send(Task::Write {
            write,
            bytes,
            answer,
        }) {
            self.queued_bytes.fetch_sub(bytes, Ordering::AcqRel);
            let (code, task) = split_send_err(err);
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
        if let Err(err) = tx.try_send(Task::ClearExpired { entry, answer }) {
            let (code, task) = split_send_err(err);
            if let Task::ClearExpired { answer, .. } = task {
                let _ = answer.resolve(ExpiredClear::Failed(code));
            }
        }
    }

    /// Wait up to `within` for the worker to clear any held expiring entry on exit.
    pub(crate) fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        let Some(tx) = &self.tx else {
            return ExpiredClear::Failed(ClipboardError::Gone);
        };
        let (reply, done) = mpsc::sync_channel(1);
        match tx.try_send(Task::ClearBeforeExit { reply }) {
            Ok(()) => match done.recv_timeout(within) {
                Ok(outcome) => outcome,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ExpiredClear::Failed(ClipboardError::Timeout)
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    ExpiredClear::Failed(ClipboardError::Gone)
                }
            },
            Err(TrySendError::Full(_)) => ExpiredClear::Failed(ClipboardError::Unavailable),
            Err(TrySendError::Disconnected(_)) => ExpiredClear::Failed(ClipboardError::Gone),
        }
    }
}

fn split_send_err(err: TrySendError<Task>) -> (ClipboardError, Task) {
    match err {
        TrySendError::Full(task) => (ClipboardError::Unavailable, task),
        TrySendError::Disconnected(task) => (ClipboardError::Gone, task),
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
        let worker = AppleClipboardWorker::spawn(
            "flui-apple-clip-test",
            BlockingOps {
                gate: Arc::clone(&gate),
                text: Some(Arc::from("lazy-data")),
                html: Some("<b>lazy</b>".into()),
            },
        );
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
