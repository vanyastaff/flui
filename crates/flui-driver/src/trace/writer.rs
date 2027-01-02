//! Writing a trace as a session runs: [`TraceOptions`] says how, and what a writer keeps.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flui_protocol::events::Event;
use flui_protocol::input_recording;
use flui_protocol::locator::DerivedLocator;
use flui_protocol::method::{ElementLocator, Method as _, WindowSnapshot};
use flui_protocol::record::{RecordEvent, RecordNativeEvent, RecordSummary};
use flui_protocol::tree::{ElementRef, WindowId};
use flui_protocol::verdict::Verdict;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::aimed;
use super::format::{
    CommandRow, EndRow, EventRow, GapReason, GapRow, Header, Privacy, ResultRow, Row, TraceError,
    WindowEvidence, leave_out_trail,
};
use super::handles::WireSchema;
use super::native::{INDEX_FILE, NativeFiles, WrittenStream, at};
use super::reader::{EVIDENCE_DIR, INPUT_FILE, NATIVE_DIR, PICTURE, ROWS_FILE, TREE};
use super::redact;
use crate::error::{Error, Result};
use crate::pixels::{Image, codec};

/// The evidence a trace keeps by default before it writes `gap` rows instead: 256 MiB.
pub const DEFAULT_EVIDENCE_BUDGET: u64 = 256 << 20;

/// When a trace is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TraceMode {
    /// Always.
    #[default]
    On,
    /// Unless the run passes: a failing or `cannot_verify` report keeps it, a passing one
    /// removes it.
    RetainOnFailure,
}

/// How a session records its trace (ADR-0241 §1–§4).
///
/// Each row is one line, written whole and handed to the OS before the next command runs, so a
/// crash leaves every row that came before and no `end`: a reader reports such a trace
/// incomplete. A write that fails (a full disk) is kept as the trace's first failure and nothing
/// more is written, never an earlier row rewritten; the session goes on, and finishing the trace
/// answers that failure. Evidence is content-addressed under `evidence/`, so a capture taken
/// twice is stored once, and evidence past the trace's budget becomes a `gap` row instead. A
/// capture shows the app's text, so it is kept only when the session keeps text or captures.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct TraceOptions {
    pub(crate) dir: PathBuf,
    pub(crate) mode: TraceMode,
    pub(crate) keep_text: bool,
    pub(crate) keep_captures: bool,
    pub(crate) evidence_budget: u64,
    pub(crate) record_layers: bool,
}

impl TraceOptions {
    /// A trace in the directory `dir` (by convention `<name>.flui-trace`), always kept, text
    /// redacted and captures left out, with the default evidence budget, holding the app's
    /// recording layers where it serves them.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            mode: TraceMode::On,
            keep_text: false,
            keep_captures: false,
            evidence_budget: DEFAULT_EVIDENCE_BUDGET,
            record_layers: true,
        }
    }

    /// Kept as `mode` says.
    pub fn mode(mut self, mode: TraceMode) -> Self {
        self.mode = mode;
        self
    }

    /// Keeping typed text, the app's text and the captures that show it when `keep_text`
    /// (ADR-0215 §5).
    pub fn keep_text(mut self, keep_text: bool) -> Self {
        self.keep_text = keep_text;
        self
    }

    /// Keeping the captures the session takes, and the window's pixels around each command that
    /// acts, waits or failed, as evidence when `keep_captures`, the text of the rows still redacted: for
    /// an app whose screen shows nothing to withhold (a password field draws its text obscured) while what
    /// is typed into it is. A trace that keeps text keeps them anyway; any other says in a result's
    /// `withheld` how many captures of the session it left out.
    pub fn keep_captures(mut self, keep_captures: bool) -> Self {
        self.keep_captures = keep_captures;
        self
    }

    /// Keeping at most `bytes` of evidence, the captures the session takes and what the window showed
    /// around each command alike, whichever comes first.
    pub fn evidence_budget(mut self, bytes: u64) -> Self {
        self.evidence_budget = bytes;
        self
    }

    /// Holding the app's input and native recordings beside the rows when `record`, where the
    /// app serves them.
    pub fn record_layers(mut self, record: bool) -> Self {
        self.record_layers = record;
        self
    }
}

/// What a finished trace came to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TraceSummary {
    /// Its directory; none when [`TraceMode::RetainOnFailure`] removed it.
    pub dir: Option<PathBuf>,
    /// How many [steps](super::Trace::steps) it holds.
    pub commands: u64,
    /// The rows and evidence files its `gap` rows stand for.
    pub gaps: u64,
    /// The captures it left out because they show the app's text
    /// ([`TraceOptions::keep_captures`]).
    pub withheld: u64,
    /// What the app's recording came to, when the trace held one.
    pub recording: Option<RecordSummary>,
    /// The native streams written, when the recording held the native layer.
    pub native: Vec<WrittenStream>,
}

/// The app's recording a trace holds.
#[derive(Debug)]
struct Recorder {
    /// The window it records, and its number there.
    window: WindowId,
    number: flui_protocol::record::RecordingNumber,
    input: File,
    native: Option<NativeFiles>,
    ended: bool,
}

/// A trace being written: see the [module docs](self).
#[derive(Debug)]
pub(crate) struct TraceWriter {
    dir: PathBuf,
    mode: TraceMode,
    /// What the protocol's rows hold, which a redaction and a search for a command's targets go along.
    schema: &'static WireSchema,
    /// Whether the trace keeps the text of the app and the person.
    keeps_text: bool,
    keep_captures: bool,
    rows: File,
    started: Duration,
    seq: u64,
    commands: u64,
    gaps: u64,
    withheld: u64,
    evidence_left: u64,
    evidence_seen: BTreeSet<String>,
    /// The window the trace is of, the main one as it began.
    window: Option<WindowId>,
    /// What the last look at a window found, which the next is compared with.
    looked: Option<WindowCapture>,
    pending_evidence: Vec<String>,
    pending_gap: u64,
    pending_withheld: u64,
    recorder: Option<Recorder>,
    /// The first write that failed; nothing is written after it.
    failure: Option<io::Error>,
    /// What this writer made in the trace's directory beside its rows, in the order it made it.
    created: Vec<CreatedFiles>,
    /// Whether this writer made the trace's directory.
    made_dir: bool,
}

/// What a look at a window found.
#[derive(Debug)]
struct WindowCapture {
    window_evidence: WindowEvidence,
    /// Its pixels, which are not encoded again while they stay the same, and the file they are in.
    picture: Option<(Image, String)>,
}

/// What a writer made, which it removes when the trace is not kept.
#[derive(Debug)]
enum CreatedFiles {
    File(PathBuf),
    /// Removed only when it is empty: another's file in it stays.
    Directory(PathBuf),
}

impl TraceWriter {
    /// Begin the trace `options` describe with `header`, at `now` on the session's clock.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when the directory already holds a trace; [`Error::Io`] when
    /// it cannot be made or the header written.
    pub(crate) fn create(options: &TraceOptions, header: &Header, now: Duration) -> Result<Self> {
        let rows_path = options.dir.join(ROWS_FILE);
        let made_dir = fs::symlink_metadata(&options.dir).is_err();
        fs::create_dir_all(&options.dir)?;
        let rows = create_new(&rows_path).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                Error::invalid_argument(format!(
                    "{} already holds a trace; a trace never writes over another",
                    options.dir.display()
                ))
            } else {
                error.into()
            }
        })?;
        let mut writer = Self {
            dir: options.dir.clone(),
            mode: options.mode,
            schema: WireSchema::of_the_protocol(),
            keeps_text: header.privacy == Privacy::KeepText,
            keep_captures: options.keep_captures || options.keep_text,
            rows,
            started: now,
            seq: 0,
            commands: 0,
            gaps: 0,
            withheld: 0,
            evidence_left: options.evidence_budget,
            evidence_seen: BTreeSet::new(),
            window: header.window.and_then(|window| window.id),
            looked: None,
            pending_evidence: Vec::new(),
            pending_gap: 0,
            pending_withheld: 0,
            recorder: None,
            failure: None,
            created: Vec::new(),
            made_dir,
        };
        let written = line(header).and_then(|header| Ok(writer.rows.write_all(&header)?));
        if let Err(error) = written {
            // A file of rows left here would refuse the next trace of the directory.
            writer.abandon();
            return Err(error);
        }
        Ok(writer)
    }

    /// Hold the app's recording number `number` of `window`, which starts from `header`, with
    /// its native layer when `native`.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when its files cannot be made.
    pub(crate) fn hold_recording(
        &mut self,
        window: WindowId,
        number: flui_protocol::record::RecordingNumber,
        header: &input_recording::Header,
        native: bool,
    ) -> Result<()> {
        // Each is made new, never opened: a file or a directory of the name that is there already
        // is another's, and is refused rather than written over.
        let input_path = self.dir.join(INPUT_FILE);
        let mut input = create_new(&input_path).map_err(|error| refused(&input_path, error))?;
        self.created.push(CreatedFiles::File(input_path));
        input.write_all(&line(header)?)?;
        let native = if native {
            let native_path = self.dir.join(NATIVE_DIR);
            fs::create_dir(&native_path).map_err(|error| refused(&native_path, error))?;
            self.created
                .push(CreatedFiles::Directory(native_path.clone()));
            Some(NativeFiles::new(native_path))
        } else {
            None
        };
        self.recorder = Some(Recorder {
            window,
            number,
            input,
            native,
            ended: false,
        });
        Ok(())
    }

    /// Remove what this writer made, the trace never started ([`Self::remove`]); a removal that
    /// fails leaves the file behind.
    pub(crate) fn abandon(self) {
        let _ = self.remove();
    }

    /// Remove what this writer made: its rows, the recordings and the evidence, and each directory
    /// it made once nothing else is in it. A file of another's stays, wherever it was put, and
    /// the directory with it. Every removal is tried; the first that fails is the answer.
    fn remove(self) -> io::Result<()> {
        let Self {
            dir,
            rows,
            recorder,
            created,
            made_dir,
            ..
        } = self;
        // Closed before they are removed: Windows removes no file that is open.
        drop((rows, recorder));
        let gone = |path: &Path, removed: io::Result<()>| match removed {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed.map_err(|error| at(path, error)),
        };
        let remove_file = |path: &Path| gone(path, fs::remove_file(path));
        let remove_dir = |path: &Path| match fs::remove_dir(path) {
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
            removed => gone(path, removed),
        };
        let mut removed = Ok(());
        // A directory was made before what is in it, so it is emptied first.
        for path in created.iter().rev() {
            removed = removed.and(match path {
                CreatedFiles::File(path) => remove_file(path),
                CreatedFiles::Directory(path) => remove_dir(path),
            });
        }
        removed = removed.and(remove_file(&dir.join(ROWS_FILE)));
        if made_dir {
            removed = removed.and(remove_dir(&dir));
        }
        removed
    }

    /// The app's recording the trace holds: its window and its number there.
    pub(crate) fn recording(&self) -> Option<(WindowId, flui_protocol::record::RecordingNumber)> {
        self.recorder
            .as_ref()
            .map(|recorder| (recorder.window, recorder.number))
    }

    /// Whether the trace keeps text.
    pub(crate) fn keeps_text(&self) -> bool {
        self.keeps_text
    }

    /// The elements the call to `method` with `params` acts on by their handles, each with the place
    /// of its target in `params`.
    pub(crate) fn elements_aimed_at(
        &self,
        method: &str,
        params: &Value,
    ) -> Vec<(String, ElementRef)> {
        aimed::elements(self.schema, method, params)
    }

    /// The window the call to `method` with `params` names, itself or by an element of it.
    pub(crate) fn window_named_by(&self, method: &str, params: &Value) -> Option<WindowId> {
        aimed::window(self.schema, method, false, params)
    }

    /// The window that `answer`, one of `method`, is of: an act through a locator that names none says
    /// which element it found.
    pub(crate) fn window_answered_by(&self, method: &str, answer: &Value) -> Option<WindowId> {
        aimed::window(self.schema, method, true, answer)
    }

    /// The window the trace is of: the main one as it began.
    pub(crate) const fn window(&self) -> Option<WindowId> {
        self.window
    }

    /// Whether the trace keeps the pixels of the app.
    pub(crate) const fn keeps_captures(&self) -> bool {
        self.keep_captures
    }

    /// Write the command `method` with `params`, sent at `now`, with `locators` of the elements it is
    /// aimed at by handle, each at the place of its target, and what the window showed where that is
    /// news; its number.
    pub(crate) fn command(
        &mut self,
        method: &str,
        mut params: Value,
        locators: Vec<(String, DerivedLocator)>,
        window_evidence: Option<WindowEvidence>,
        now: Duration,
    ) -> u64 {
        self.write_gap();
        if !self.keeps_text {
            redact::params(self.schema, method, &mut params);
        }
        redact::leave_out_files(method, &mut params);
        let locators = locators
            .into_iter()
            .filter_map(|(place, derived)| {
                let mut answer = serde_json::to_value(derived).ok()?;
                // A derived locator quotes the app, where one the caller wrote quotes the test.
                if !self.keeps_text {
                    redact::output(self.schema, ElementLocator::NAME, &mut answer);
                }
                Some((place, answer.get_mut("locator")?.take()))
            })
            .collect();
        self.seq += 1;
        self.commands += 1;
        self.pending_evidence.clear();
        self.pending_withheld = 0;
        let row = Row::Command(CommandRow {
            seq: self.seq,
            t_ms: self.millis(now),
            method: method.to_owned(),
            params,
            locators,
            shown: window_evidence,
        });
        self.write_row(&row);
        self.seq
    }

    /// Marks the evidence lost since the last row, if any was.
    fn write_gap(&mut self) {
        let rows = std::mem::take(&mut self.pending_gap);
        if rows > 0 {
            self.gaps = self.gaps.saturating_add(rows);
            self.write_row(&Row::Gap(GapRow {
                rows,
                reason: GapReason::EvidenceLost,
            }));
        }
    }

    /// Write what command `seq`, a call to `method`, came to at `now`, with the evidence it left and
    /// what the window showed after it.
    pub(crate) fn result(
        &mut self,
        seq: u64,
        method: &str,
        outcome: std::result::Result<Value, &Error>,
        window_evidence: Option<WindowEvidence>,
        now: Duration,
    ) {
        self.write_gap();
        let withheld = std::mem::take(&mut self.pending_withheld);
        self.withheld = self.withheld.saturating_add(withheld);
        let (ok, error) = match outcome {
            Ok(mut value) => {
                leave_out_trail(&mut value);
                if !self.keeps_text {
                    redact::output(self.schema, method, &mut value);
                }
                (Some(value), None)
            }
            Err(error) => {
                if error.is_of_another_run() {
                    // No step of this trace: see `Trace::steps`.
                    self.commands -= 1;
                }
                let keeps = self.keeps_text() && !redact::may_quote_a_file(method, error);
                (None, Some(TraceError::of(error, keeps)))
            }
        };
        let row = Row::Result(ResultRow {
            seq,
            t_ms: self.millis(now),
            ok,
            error,
            evidence: std::mem::take(&mut self.pending_evidence),
            withheld,
            shown: window_evidence,
        });
        self.write_row(&row);
    }

    /// Take `events`, of which the connection dropped `dropped` before they were taken, at
    /// `now`: the app's recording rows go to its files, the rest become `event` rows. Whether
    /// each event was the trace's own recording's, in order.
    pub(crate) fn events(&mut self, events: &[Event], dropped: u64, now: Duration) -> Vec<bool> {
        if dropped > 0 {
            self.gaps = self.gaps.saturating_add(dropped);
            self.write_row(&Row::Gap(GapRow {
                rows: dropped,
                reason: GapReason::EventsDropped,
            }));
            // The rows of the recording may be among them, of its input layer and of any of its
            // native streams: each file says so where a replay reads it, rather than running
            // past the hole. Which events were lost is not known, so every stream the loss may
            // have touched gets the gap. Once the recording ended, no line of it is left to lose.
            if let Some(recorder) = self.recorder.as_mut()
                && !recorder.ended
            {
                let input = line(&input_recording::Row::Gap { rows: dropped })
                    .map_err(io::Error::other)
                    .and_then(|bytes| recorder.input.write_all(&bytes));
                let native = recorder
                    .native
                    .as_mut()
                    .map_or(Ok(()), |native| native.lose(dropped));
                self.keep_failure(input);
                self.keep_failure(native);
            }
        }
        let t_ms = self.millis(now);
        let mut rows_batch: Vec<u8> = Vec::new();
        let mut input_batch: Vec<u8> = Vec::new();
        let mut belonged = Vec::with_capacity(events.len());
        for event in events {
            let owned = match event {
                Event::RecordingRow(record) => self.append_input_row(record, &mut input_batch),
                Event::RecordingNativeLine(native) => {
                    self.flush_input_batch(&mut input_batch);
                    self.native_line(native)
                }
                other => {
                    self.append_event_row(other, t_ms, &mut rows_batch);
                    false
                }
            };
            belonged.push(owned);
        }
        self.flush_input_batch(&mut input_batch);
        self.flush_rows_batch(&mut rows_batch);
        belonged
    }

    fn append_input_row(&mut self, event: &RecordEvent, batch: &mut Vec<u8>) -> bool {
        let Some(recorder) = self.recorder.as_mut() else {
            return false;
        };
        if event.window != recorder.window || event.recording != recorder.number {
            return false;
        }
        if !recorder.ended {
            if matches!(event.row, input_recording::Row::End { .. }) {
                recorder.ended = true;
            }
            if self.failure.is_none()
                && let Err(error) = append_line(&event.row, batch)
            {
                self.flush_input_batch(batch);
                self.keep_failure(Err(io::Error::other(error)));
            }
        }
        true
    }

    fn flush_input_batch(&mut self, batch: &mut Vec<u8>) {
        if batch.is_empty() {
            return;
        }
        let bytes = std::mem::take(batch);
        if self.failure.is_none()
            && let Some(recorder) = self.recorder.as_mut()
        {
            let written = recorder.input.write_all(&bytes);
            self.keep_failure(written);
        }
    }

    fn flush_rows_batch(&mut self, batch: &mut Vec<u8>) {
        if batch.is_empty() {
            return;
        }
        let bytes = std::mem::take(batch);
        if self.failure.is_none() {
            let written = self.rows.write_all(&bytes);
            self.keep_failure(written);
        }
    }

    fn native_line(&mut self, event: &RecordNativeEvent) -> bool {
        let Some(recorder) = self.recorder.as_mut() else {
            return false;
        };
        if event.window != recorder.window || event.recording != recorder.number {
            return false;
        }
        if let Some(native) = recorder.native.as_mut() {
            let written = native.take(event.stream, &event.line);
            self.keep_failure(written);
        }
        true
    }

    fn append_event_row(&mut self, event: &Event, t_ms: u64, batch: &mut Vec<u8>) {
        if self.failure.is_some() {
            return;
        }
        let Ok(mut value) = serde_json::to_value(event) else {
            return;
        };
        if !self.keeps_text {
            redact::event(self.schema, &mut value);
        }
        let name = value
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let params = value
            .as_object_mut()
            .and_then(|fields| fields.remove("params"))
            .unwrap_or(Value::Null);
        let row = Row::Event(EventRow { t_ms, name, params });
        if let Err(error) = append_line(&row, batch) {
            self.flush_rows_batch(batch);
            self.keep_failure(Err(io::Error::other(error)));
        }
    }

    /// Keep `image` as evidence of the command being run, or count it in that command's `gap`
    /// when it is past the budget, and in its result's `withheld` when the trace keeps no
    /// captures.
    pub(crate) fn evidence_png(&mut self, image: &Image) {
        if !self.keep_captures {
            self.pending_withheld = self.pending_withheld.saturating_add(1);
            return;
        }
        let kept = self.keep_png(image);
        self.pending_evidence.extend(kept);
    }

    /// The file that holds `image`, a capture; none for one it could not hold, which the next `gap`
    /// counts.
    fn keep_png(&mut self, image: &Image) -> Option<String> {
        let Ok(bytes) = codec::encode(image) else {
            self.lose_evidence();
            return None;
        };
        self.keep_evidence(&bytes, PICTURE)
    }

    /// The file that holds `bytes`, a kind of evidence named `extension`; none for what is past the
    /// budget or could not be written, which the next `gap` counts.
    fn keep_evidence(&mut self, bytes: &[u8], extension: &str) -> Option<String> {
        let name = format!("{EVIDENCE_DIR}/{}.{extension}", sha256_hex(bytes));
        if self.evidence_seen.contains(&name) {
            return Some(name);
        }
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if size > self.evidence_left || self.failure.is_some() {
            self.lose_evidence();
            return None;
        }
        let written = self.write_evidence(&name, bytes);
        let is_written = written.is_ok();
        self.keep_failure(written);
        if !is_written {
            self.lose_evidence();
            return None;
        }
        self.evidence_left -= size;
        self.evidence_seen.insert(name.clone());
        Some(name)
    }

    /// The file that holds `tree`, an answer of `window.snapshot`. Its text is redacted first unless
    /// the trace keeps text, so its name says nothing of that either. Its revision is left out: it counts
    /// what the window published, and two looks at the same elements are one file.
    pub(crate) fn keep_tree(&mut self, mut tree: Value) -> Option<String> {
        if let Some(tree) = tree.as_object_mut() {
            tree.remove("revision");
        }
        if !self.keeps_text {
            redact::output(self.schema, WindowSnapshot::NAME, &mut tree);
        }
        let Ok(bytes) = serde_json::to_vec(&tree) else {
            self.lose_evidence();
            return None;
        };
        self.keep_evidence(&bytes, TREE)
    }

    /// What the last look found.
    pub(crate) fn showed_last(&self) -> Option<WindowEvidence> {
        self.looked
            .as_ref()
            .map(|looked| looked.window_evidence.clone())
    }

    /// Keeps what a look at `window` found: the elements of the file `tree`, and its `picture`.
    pub(crate) fn keep_look(
        &mut self,
        window: WindowId,
        tree: Option<String>,
        picture: Option<Image>,
    ) -> WindowEvidence {
        let last = self.looked.take().and_then(|looked| looked.picture);
        let picture = picture.and_then(|image| {
            let name = match last {
                Some((same, name)) if same == image => name,
                _ => self.keep_png(&image)?,
            };
            Some((image, name))
        });
        let window_evidence = WindowEvidence {
            window,
            tree,
            picture: picture.as_ref().map(|(_, name)| name.clone()),
        };
        self.looked = Some(WindowCapture {
            window_evidence: window_evidence.clone(),
            picture,
        });
        window_evidence
    }

    /// Counts a capture of the command being run that could not be read in its `gap`.
    pub(crate) fn lose_evidence(&mut self) {
        self.pending_gap = self.pending_gap.saturating_add(1);
    }

    /// Write `bytes` at `name` under the trace's directory. A file that is there already is left
    /// as it is: the one its name says when it holds `bytes`, and another's, refused, when not.
    fn write_evidence(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let folder = self.dir.join(EVIDENCE_DIR);
        match fs::create_dir(&folder) {
            Ok(()) => self.created.push(CreatedFiles::Directory(folder)),
            // A link there would take the captures elsewhere, where no reader follows it.
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && fs::symlink_metadata(&folder)?.is_dir() => {}
            Err(error) => return Err(at(&folder, error)),
        }
        let path = self.dir.join(name);
        let mut file = match create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return if fs::read(&path).is_ok_and(|there| there == bytes) {
                    Ok(())
                } else {
                    Err(at(&path, error))
                };
            }
            Err(error) => return Err(at(&path, error)),
        };
        let written = file.write_all(bytes);
        if let Err(error) = written {
            // Part of a capture under the name of the whole one would be refused as another's.
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(at(&path, error));
        }
        self.created.push(CreatedFiles::File(path));
        Ok(())
    }

    /// End the trace with its `end` row after `stopped`, what the app's recording came to: its
    /// native streams' files are written, and a trace kept only on failure is removed when
    /// `verdict` is a pass.
    ///
    /// # Errors
    ///
    /// The trace's first failed write, with the trace left without its `end`; [`Error::Io`] when
    /// the native files or the removal fail.
    pub(crate) fn finish(
        mut self,
        stopped: Option<RecordSummary>,
        verdict: Verdict,
    ) -> Result<TraceSummary> {
        let native = match self.recorder.take().and_then(|recorder| recorder.native) {
            Some(native) => {
                let dir = native.dir().to_owned();
                match native.finish() {
                    Ok(streams) => {
                        let files = streams.iter().filter_map(|stream| stream.file.as_deref());
                        self.created.extend(
                            files
                                .chain([INDEX_FILE])
                                .map(|file| CreatedFiles::File(dir.join(file))),
                        );
                        streams
                    }
                    Err(error) => {
                        self.keep_failure(Err(error));
                        Vec::new()
                    }
                }
            }
            None => Vec::new(),
        };
        self.write_row(&Row::End(EndRow::default()));
        if let Some(failure) = self.failure.take() {
            return Err(Error::Io(io::Error::new(
                failure.kind(),
                format!(
                    "the trace at {} stopped at a failed write: {failure}",
                    self.dir.display()
                ),
            )));
        }
        self.rows.flush()?;
        let kept = self.mode == TraceMode::On || verdict != Verdict::Pass;
        let summary = TraceSummary {
            dir: kept.then(|| self.dir.clone()),
            commands: self.commands,
            gaps: self.gaps,
            withheld: self.withheld,
            recording: stopped,
            native,
        };
        if !kept {
            self.remove()?;
        }
        Ok(summary)
    }

    /// The directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    fn millis(&self, now: Duration) -> u64 {
        u64::try_from(now.saturating_sub(self.started).as_millis()).unwrap_or(u64::MAX)
    }

    fn write_row(&mut self, row: &Row) {
        if self.failure.is_some() {
            return;
        }
        let written = line(row)
            .map_err(io::Error::other)
            .and_then(|bytes| self.rows.write_all(&bytes));
        self.keep_failure(written);
    }

    /// Whether a write failed: no row after it is written.
    pub(crate) const fn has_failed(&self) -> bool {
        self.failure.is_some()
    }

    fn keep_failure(&mut self, written: io::Result<()>) {
        if let Err(error) = written
            && self.failure.is_none()
        {
            self.failure = Some(error);
        }
    }
}

/// `value` as one line, its newline included.
fn line(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    append_line(value, &mut bytes)?;
    Ok(bytes)
}

/// Appends `value` as one JSON line (newline included) onto `out`, rolling back any partial bytes
/// on a serialization error.
fn append_line(value: &impl Serialize, out: &mut Vec<u8>) -> Result<()> {
    let start = out.len();
    if let Err(error) = serde_json::to_writer(&mut *out, value) {
        out.truncate(start);
        return Err(Error::Protocol {
            message: format!("a trace row did not serialize: {error}"),
        });
    }
    out.push(b'\n');
    Ok(())
}

/// A file made at `path`, which must not be there: one that is (another's, or a link) fails with
/// [`io::ErrorKind::AlreadyExists`], never opened.
fn create_new(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// `error` of making `path`: a refusal when something of the name is there already.
fn refused(path: &Path, error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::AlreadyExists {
        Error::invalid_argument(format!(
            "{} is there already; a trace never writes over another's files",
            path.display()
        ))
    } else {
        error.into()
    }
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("BUG: writing to a String cannot fail");
            hex
        })
}
