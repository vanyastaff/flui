//! A running app's input recording, written as a recording file (ADR-0288 §11).
//!
//! `recording.start` answers the recording's header, and each row then arrives as a `record`
//! event. The connection's sink ([`Recording::new`], ADR-0421 §8) writes the header and the rows as the
//! input recording's JSON Lines (ADR-0215 §3), the format `flui-testing`'s `RecordingReader`
//! replays, on the thread that reads them: a slow disk slows the reading, and no row waits in a
//! queue that could drop it. Each line is flushed as it is written, so a recording cut short keeps
//! every row that arrived.
//!
//! A recording ends with its `end` row: when the caller asks it to stop (`recording.stop`, whose
//! answer comes once the `end` row went out), or when the app ends it, because the window it
//! was started on closed or the runtime went.
//!
//! A recording that holds the native layer is also sent each backend stream's lines as
//! `recording.native_line` events; the driver's [`NativeFiles`] writes them, one native recording per
//! stream.

use std::convert::Infallible;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use flui_driver::trace::native::NativeFiles;
use flui_driver::{Driver, Error};
use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::events::Event;
use flui_protocol::input_recording::Row;
use flui_protocol::method::{RecordingStart, RecordingStop};
use flui_protocol::record::{
    RecordEvent, RecordNativeEvent, RecordParams, RecordStopParams, RecordSummary,
    Recording as Started, RecordingNumber,
};
use flui_protocol::tree::WindowId;
use serde::Serialize;

use super::named_window::of_its_run;

/// How often a recording looks at whether it was asked to stop.
const POLL: Duration = Duration::from_millis(100);

/// How many bytes of rows and native lines wait for the header to be written, as the wire spells
/// them. The app sends none before it has answered the start, so only those wait that come while
/// the answer is on its way to the command.
const EARLY_BYTES: usize = 16 << 20;

/// Why a recording ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The caller stopped it.
    Stopped,
    /// The app ended it: the window it was started on closed, or the runtime went.
    ByApp,
}

/// A recording that ended with its `end` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FinishedRecording {
    /// What the app says it came to.
    pub(crate) summary: RecordSummary,
    /// Why it ended.
    pub(crate) ending: Ending,
}

/// Why a recording did not end with its `end` row.
#[derive(Debug)]
pub(crate) enum RecordFailure {
    /// `recording.start` failed, or its header never came; nothing was written.
    Start(Error),
    /// The conversation broke after the header was written: what is written holds `rows`
    /// rows and no `end` row, or misses some.
    Broken {
        /// The rows written, as [`RecordSummary::rows`] counts them.
        rows: u64,
        /// What broke.
        why: String,
    },
    /// The recording's first line could not be written, so nothing of it was kept.
    Create(io::Error),
    /// A later line could not be written.
    Write(io::Error),
    /// A native stream's line could not be written; the error names the file.
    Native(io::Error),
}

/// One recording on its way to its files: the connection's thread writes the rows, the command
/// starts it, waits for its end and stops it ([`Self::run`]).
pub(crate) struct Recording<W: Send> {
    written: Arc<CrossThreadMutex<RecordingWriter<W>>>,
    /// Closed by the sink once the recording is over, and with the conversation.
    over: mpsc::Receiver<Infallible>,
}

impl<W: Write + Send + 'static> Recording<W> {
    /// A recording that goes into `out`, and its native streams into `native`; and the sink that
    /// writes its rows, for the connection it is recorded over ([`Driver::observe_events`]).
    pub(crate) fn new(
        out: W,
        native: Option<NativeFiles>,
    ) -> (Self, impl FnMut(Event) + Send + 'static) {
        let written = Arc::new(CrossThreadMutex::new(RecordingWriter {
            out,
            native,
            rows: 0,
            stage: Stage::Unstarted {
                early: Vec::new(),
                bytes: 0,
            },
        }));
        let (going_on, over) = mpsc::channel();
        let sink = {
            let written = Arc::clone(&written);
            let mut going_on = Some(going_on);
            move |event| {
                if written.lock().event(event) {
                    drop(going_on.take());
                }
            }
        };
        (Self { written, over }, sink)
    }

    /// Records `params` over `app`, whose events go to this recording's sink, until `stop` answers
    /// true or the app ends the recording.
    pub(crate) fn run(
        &self,
        app: &mut Driver,
        params: RecordParams,
        stop: impl Fn() -> bool,
    ) -> Result<FinishedRecording, RecordFailure> {
        let started = app
            .call::<RecordingStart>(params)
            .map_err(|error| RecordFailure::Start(of_its_run(error, app)))?;
        let ours = RecordStopParams::new(started.window, started.recording);
        let mut is_over = self.written.lock().start(&started);
        while !is_over && !stop() {
            is_over = self.over.recv_timeout(POLL) == Err(RecvTimeoutError::Disconnected);
        }
        // An app that ended the recording itself let its lease go with it, so a stop would be
        // answered `gone`; one that went is asked, and the refusal says how.
        let ended = self.written.lock().is_over();
        let stopped = (!ended).then(|| {
            app.call::<RecordingStop>(ours)
                .map_err(|error| of_its_run(error, app))
        });
        // The rows admitted before the stop, and the `end` row, were written before its answer
        // was handed over.
        let (_, lost) = app.take_events();
        self.written.lock().outcome(stopped, lost)
    }

    /// The native streams, for their files to be finished: once `app` has gone, whose sink
    /// writes to them.
    pub(crate) fn into_native(self, app: Driver) -> Option<NativeFiles> {
        drop(app);
        self.written.lock().native.take()
    }
}

/// The rows of one recording, as they are written.
struct RecordingWriter<W: Send> {
    out: W,
    /// Where the native streams go, when the recording holds them.
    native: Option<NativeFiles>,
    /// The rows written, as [`RecordSummary::rows`] counts them: the header, the `gap` rows
    /// and the `end` row aside.
    rows: u64,
    stage: Stage,
}

/// How far a recording is.
enum Stage {
    /// The app has not answered the start, or its answer has not reached the command.
    Unstarted {
        /// What came before that answer.
        early: Vec<Event>,
        /// How long they are, as the wire spells them.
        bytes: usize,
    },
    /// The header is written, and the rows follow it.
    Going(Of),
    /// The `end` row is written.
    Ended {
        of: Of,
        /// The rows the tap lost, as the `end` row counts them.
        lost_rows: u64,
    },
    /// Nothing more is written; the failure until it is told ([`RecordingWriter::outcome`]).
    Failed(Option<RecordFailure>),
}

/// The window a recording was started on and its number, which counts in that window alone.
type Of = (WindowId, RecordingNumber);

impl<W: Write + Send> RecordingWriter<W> {
    /// Whether the recording needs no more rows.
    fn is_over(&self) -> bool {
        matches!(self.stage, Stage::Ended { .. } | Stage::Failed(_))
    }

    /// Writes the header `started` answered with, then what came before it; whether the
    /// recording is over already.
    fn start(&mut self, started: &Started) -> bool {
        let going = Stage::Going((started.window, started.recording));
        match std::mem::replace(&mut self.stage, going) {
            Stage::Unstarted { early, .. } => {
                if let Err(error) = line(&mut self.out, &started.header) {
                    self.stage = Stage::Failed(Some(RecordFailure::Create(error)));
                }
                for event in early {
                    self.event(event);
                }
            }
            over => self.stage = over,
        }
        self.is_over()
    }

    /// Writes `event` when it is one of this recording's rows or native lines; whether the
    /// recording is over.
    fn event(&mut self, event: Event) -> bool {
        let written = match event {
            Event::RecordingRow(event) => self.row(event),
            Event::RecordingNativeLine(event) => self.native_line(event),
            _ => Ok(()),
        };
        if let Err(failure) = written {
            self.stage = Stage::Failed(Some(failure));
        }
        self.is_over()
    }

    /// Writes `event`'s line to its stream when it is one of this recording's. A stream's
    /// lines that come after the input's `end` row still are: they were admitted before it.
    fn native_line(&mut self, event: Box<RecordNativeEvent>) -> Result<(), RecordFailure> {
        match (&self.stage, &mut self.native) {
            (Stage::Unstarted { .. }, _) => self.keep(Event::RecordingNativeLine(event)),
            (Stage::Going(of) | Stage::Ended { of, .. }, Some(native))
                if *of == (event.window, event.recording) =>
            {
                native
                    .take(event.stream, &event.line)
                    .map_err(RecordFailure::Native)
            }
            _ => Ok(()),
        }
    }

    /// Writes `event`'s row when it is one of this recording's and its `end` row is not
    /// written yet.
    fn row(&mut self, event: Box<RecordEvent>) -> Result<(), RecordFailure> {
        let of = match self.stage {
            Stage::Unstarted { .. } => return self.keep(Event::RecordingRow(event)),
            Stage::Going(of) if of == (event.window, event.recording) => of,
            _ => return Ok(()),
        };
        line(&mut self.out, &event.row).map_err(RecordFailure::Write)?;
        match event.row {
            Row::End { lost_rows } => self.stage = Stage::Ended { of, lost_rows },
            Row::Gap { .. } => {}
            _ => self.rows += 1,
        }
        Ok(())
    }

    /// Keeps `event` until the header is written. More than there is room for is no answer to a start:
    /// the recording fails as one that did not, with nothing written.
    fn keep(&mut self, event: Event) -> Result<(), RecordFailure> {
        let Stage::Unstarted { early, bytes } = &mut self.stage else {
            return Ok(());
        };
        let long = serde_json::to_vec(&event).map_or(EARLY_BYTES, |line| line.len());
        if long > EARLY_BYTES - *bytes {
            return Err(RecordFailure::Start(Error::Protocol {
                message: format!("{EARLY_BYTES} bytes of rows came before the recording's header"),
            }));
        }
        *bytes += long;
        early.push(event);
        Ok(())
    }

    /// What the recording came to: `stopped` is the app's answer to the stop, when it was asked,
    /// and `lost` how many events never got here. Nothing is written after one that failed, so
    /// the files hold what the failure says they do.
    fn outcome(
        &mut self,
        stopped: Option<Result<RecordSummary, Error>>,
        lost: u64,
    ) -> Result<FinishedRecording, RecordFailure> {
        let failure = match (&mut self.stage, stopped) {
            (Stage::Failed(failure), _) => {
                failure.take().unwrap_or_else(|| RecordFailure::Broken {
                    rows: self.rows,
                    why: "it had failed already".to_owned(),
                })
            }
            _ if lost > 0 => {
                self.broken(format!("{lost} events were lost before they were written"))
            }
            (Stage::Ended { .. }, Some(Ok(summary))) => {
                return Ok(FinishedRecording {
                    summary,
                    ending: Ending::Stopped,
                });
            }
            // It ended before it was asked to, or while it was: the `end` row carries what the
            // summary would.
            (Stage::Ended { lost_rows, .. }, None | Some(Err(_))) => {
                return Ok(FinishedRecording {
                    summary: RecordSummary::new(self.rows, *lost_rows, true),
                    ending: Ending::ByApp,
                });
            }
            (_, Some(Err(error))) => self.broken(error.to_string()),
            (_, None | Some(Ok(_))) => {
                self.broken("the app answered the stop before the recording's end".to_owned())
            }
        };
        self.stage = Stage::Failed(None);
        Err(failure)
    }

    /// The recording broke off, for `why`.
    fn broken(&self, why: String) -> RecordFailure {
        RecordFailure::Broken {
            rows: self.rows,
            why,
        }
    }
}

/// Writes `value` as one line and flushes it.
fn line(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)
        .map_err(io::Error::from)
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use super::*;

    /// What is written, up to `room` lines: a disk that fills.
    #[derive(Clone)]
    struct Disk {
        written: Arc<CrossThreadMutex<Vec<u8>>>,
        room: Arc<AtomicUsize>,
    }

    impl Disk {
        fn with_room(room: usize) -> Self {
            Self {
                written: Arc::new(CrossThreadMutex::new(Vec::new())),
                room: Arc::new(AtomicUsize::new(room)),
            }
        }

        /// Makes room for whatever is written next.
        fn free(&self) {
            self.room.store(usize::MAX, Ordering::SeqCst);
        }

        fn lines(&self) -> Vec<serde_json::Value> {
            String::from_utf8(self.written.lock().clone())
                .expect("text")
                .lines()
                .map(|line| serde_json::from_str(line).expect("a line of JSON"))
                .collect()
        }
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut written = self.written.lock();
            if written.split(|byte| *byte == b'\n').count() > self.room.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::StorageFull.into());
            }
            written.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn header() -> serde_json::Value {
        json!({ "flui_recording": 7, "clock": "virtual", "windows": [{ "window": 1, "scale_factor": 2.0 }] })
    }

    /// Recording 7 of the window `w1`, as the app answers its start.
    fn started() -> Started {
        serde_json::from_value(json!({ "window": "w1", "recording": 7, "header": header() }))
            .expect("a started recording")
    }

    fn deadline(t: u64) -> serde_json::Value {
        json!({ "deadline": { "window": 1, "t": t, "member": 1 } })
    }

    /// The event carrying `row` of recording 7.
    fn event(row: &serde_json::Value) -> Event {
        serde_json::from_value(json!({
            "event": "recording.row", "params": { "recording": 7, "window": "w1", "row": row },
        }))
        .expect("a row's event")
    }

    fn is_going_on(recording: &Recording<Disk>) -> bool {
        recording.over.try_recv() == Err(mpsc::TryRecvError::Empty)
    }

    /// The connection's thread may hear a row before the command has read the answer that carries
    /// the header: the file still begins with the header.
    #[test]
    fn a_row_that_comes_before_the_header_is_written_after_it() {
        let disk = Disk::with_room(usize::MAX);
        let (recording, mut sink) = Recording::new(disk.clone(), None);
        sink(event(&deadline(1)));
        assert!(disk.lines().is_empty(), "no row without its header");
        assert!(!recording.written.lock().start(&started()));
        sink(event(&deadline(2)));
        assert_eq!(disk.lines().len(), 3);
        assert_eq!(disk.lines()[1..], [deadline(1), deadline(2)]);
        assert!(is_going_on(&recording));

        let end = json!({ "end": { "lost_rows": 0 } });
        sink(event(&end));
        assert_eq!(disk.lines().last(), Some(&end));
        assert!(!is_going_on(&recording), "the end row wakes the command");
    }

    /// What waits for the header is bounded: an app that sends rows and never answers the start
    /// breaks the recording, not the command's memory.
    #[test]
    fn rows_that_wait_for_a_header_are_bounded() {
        use flui_protocol::native_recording::{Ime, ImeEvent, Row};

        let disk = Disk::with_room(usize::MAX);
        let (recording, mut sink) = Recording::new(disk.clone(), None);
        let long: Event = serde_json::from_value(json!({
            "event": "recording.native_line",
            "params": {
                "recording": 7, "window": "w1", "stream": 1,
                "line": { "row": Row::Ime { ime: Ime::Event(ImeEvent::Commit("x".repeat(EARLY_BYTES / 4))), redacted: false } },
            },
        }))
        .expect("a native line's event");
        for _ in 0..3 {
            sink(long.clone());
        }
        assert!(is_going_on(&recording));
        sink(long);
        assert!(!is_going_on(&recording));
        assert!(recording.written.lock().start(&started()));
        assert!(matches!(
            recording.written.lock().outcome(None, 0),
            Err(RecordFailure::Start(Error::Protocol { .. }))
        ));
        assert!(
            disk.lines().is_empty(),
            "no header over rows that are missing"
        );
    }

    /// The first line that cannot be written ends the recording and is the failure told; nothing
    /// is written after it.
    #[test]
    fn a_line_that_cannot_be_written_ends_the_recording() {
        let disk = Disk::with_room(2);
        let (recording, mut sink) = Recording::new(disk.clone(), None);
        assert!(!recording.written.lock().start(&started()));
        sink(event(&deadline(1)));
        assert!(is_going_on(&recording));
        sink(event(&deadline(2)));
        assert!(!is_going_on(&recording));
        sink(event(&json!({ "end": { "lost_rows": 0 } })));
        assert!(matches!(
            recording.written.lock().outcome(None, 0),
            Err(RecordFailure::Write(error)) if error.kind() == io::ErrorKind::StorageFull
        ));
        disk.free();
        sink(event(&deadline(3)));
        assert_eq!(
            disk.lines().len(),
            2,
            "no row after the hole, once there is room again"
        );

        let (recording, _sink) = Recording::new(Disk::with_room(0), None);
        assert!(recording.written.lock().start(&started()));
        assert!(matches!(
            recording.written.lock().outcome(None, 0),
            Err(RecordFailure::Create(_))
        ));
    }

    /// Events the connection lost leave a hole in the file, whatever the app says of it.
    #[test]
    fn a_recording_that_lost_events_is_broken() {
        let (recording, mut sink) = Recording::new(Disk::with_room(usize::MAX), None);
        assert!(!recording.written.lock().start(&started()));
        sink(event(&deadline(1)));
        sink(event(&json!({ "end": { "lost_rows": 0 } })));
        let outcome = recording
            .written
            .lock()
            .outcome(Some(Ok(RecordSummary::new(3, 0, true))), 2);
        assert!(
            matches!(&outcome, Err(RecordFailure::Broken { rows: 1, why }) if why.starts_with("2 events")),
            "{outcome:?}"
        );
    }
}
