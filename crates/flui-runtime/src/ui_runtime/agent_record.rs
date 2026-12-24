//! The recordings agents ask of a UI runtime (`recording.start`, ADR-0288 §11, ADR-0421 §1).
//!
//! A recording is a hold of the lease `recording.start` was asked through: a tap beside the
//! application's own (ADR-0215 §1) that turns every row the runtime delivers into the recording
//! format and writes it to the lease's one stream as a `recording.row` event. The stream is
//! bounded, so a reader that falls behind costs the runtime nothing but its own rows: the rows
//! that do not fit are counted, and the next row that fits is preceded by a `gap` row naming
//! how many were lost. The native layer's lines take at most [`NATIVE_ROWS`] of the stream's
//! places, so a backend's readings never crowd out the rows a replay needs first. The `end` row
//! always fits, and counts every row the recording lost, the tap's and the stream's. The
//! recording's [`RecordSummary`] is counted as each row is written, so `recording.stop` answers
//! it as the tap ends.
//!
//! A recording ends with its `end` row when `recording.stop` names it and when the window it
//! was started on closes. Its lease ending removes the tap with no row sent: the lease's reader
//! went. A tap removed before its `end` row (its registry already gone) ends the recording
//! without one.
//!
//! A runtime holds at most [`MAX_RECORDINGS`] recordings, its observers' leases at most
//! [`MAX_OBSERVER_RECORDINGS`] of them, so a driver always finds a place; one lease holds at most
//! [`MAX_LEASE_RECORDINGS`].

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Weak};

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::error::HandleKind;
use flui_protocol::events::Event;
use flui_protocol::input_recording::{self as rec, Row};
use flui_protocol::method;
use flui_protocol::record::{
    RecordEvent, RecordLayer, RecordNativeEvent, RecordParams, RecordStopParams, RecordSummary,
    Recording, RecordingNumber,
};
use flui_protocol::session::ClientRole;
use flui_protocol::{native_recording, tree::WindowId};
use flui_scheduler::ClockSource;
use flui_view::__runtime::LeaseLines;
use smallvec::SmallVec;

use super::UiRuntime;
use super::agent::AgentError;
use super::agent_lease::{MAX_LEASE_RECORDINGS, MAX_OBSERVER_RECORDINGS};
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::input_record::InputRecord;
use crate::input_tap::{InputTap, InputTapHandle};
use crate::recording_wire::{Privacy, record_to_wire, start_to_wire};

/// The most recordings one UI runtime holds at once, over all its windows' leases. One past it
/// is refused with [`AgentError::TooManyRecordings`].
pub(crate) const MAX_RECORDINGS: usize = 8;

/// The most lines a lease's stream holds when a recording writes a native line: the rest of it
/// is the input's and the events', so a backend's readings never crowd out the rows a replay
/// needs first.
const NATIVE_ROWS: usize = LeaseLines::CAPACITY * 3 / 4;

/// What one recording has written, and what it owes.
#[derive(Default)]
struct WriterState {
    /// Input rows lost since the last input `gap` row was written.
    missed: u64,
    /// Input rows lost in all.
    lost: u64,
    /// Per native stream, the rows lost since its last `gap` line was written.
    native_missed: BTreeMap<u32, u64>,
    /// What the recording came to, counted as each row is written.
    summary: RecordSummary,
    /// Nothing is written after what is there: the `end` row went, or the tap went without it.
    ended: bool,
}

/// One recording's writer into its lease's stream, shared by its tap, the native fan-out and the
/// hold.
struct RecordQueue {
    lines: Arc<LeaseLines>,
    window: WindowId,
    number: RecordingNumber,
    state: CrossThreadMutex<WriterState>,
}

impl RecordQueue {
    fn new(lines: Arc<LeaseLines>, window: WindowId, number: RecordingNumber) -> Self {
        Self {
            lines,
            window,
            number,
            state: CrossThreadMutex::new(WriterState::default()),
        }
    }

    fn row_event(&self, row: Row) -> Event {
        Event::RecordingRow(Box::new(RecordEvent::new(self.number, self.window, row)))
    }

    fn native_event(&self, stream: u32, line: native_recording::Line) -> Event {
        Event::RecordingNativeLine(Box::new(RecordNativeEvent::new(
            self.number,
            self.window,
            stream,
            line,
        )))
    }

    /// Write input `row` when there is room, or count it lost; whether a row was written.
    #[must_use]
    fn push(&self, row: Row) -> bool {
        let mut state = self.state.lock();
        if state.ended {
            return false;
        }
        let mut written = false;
        if state.missed > 0 {
            let rows = state.missed;
            if self
                .lines
                .try_push(self.row_event(Row::Gap { rows }))
                .is_err()
            {
                state.missed = state.missed.saturating_add(1);
                state.lost = state.lost.saturating_add(1);
                return false;
            }
            state.missed = 0;
            state.summary.lost_rows = state.summary.lost_rows.saturating_add(rows);
            written = true;
        }
        if self.lines.try_push(self.row_event(row)).is_ok() {
            state.summary.rows = state.summary.rows.saturating_add(1);
            return true;
        }
        state.missed = state.missed.saturating_add(1);
        state.lost = state.lost.saturating_add(1);
        written
    }

    /// Write `line` of native `stream`, or count it lost when the native layer's share of the
    /// stream is full; whether a line was written.
    #[must_use]
    fn push_native(&self, stream: u32, line: native_recording::Line) -> bool {
        let mut state = self.state.lock();
        // A gap the fan-out writes (the setup lines its bound let go before this recording
        // joined) counts toward the summary once written, as the recording's own gaps do.
        let gap_rows = match &line {
            native_recording::Line::Gap { rows } => *rows,
            _ => 0,
        };
        if state.ended {
            return false;
        }
        if self.lines.len() >= NATIVE_ROWS {
            miss_native(&mut state, stream);
            return false;
        }
        let mut written = false;
        if let Some(rows) = state.native_missed.remove(&stream) {
            let gap = self.native_event(stream, native_recording::Line::Gap { rows });
            if self.lines.try_push(gap).is_err() {
                state.native_missed.insert(stream, rows.saturating_add(1));
                return false;
            }
            state.summary.native_lost_rows = state.summary.native_lost_rows.saturating_add(rows);
            written = true;
        }
        if self.lines.len() >= NATIVE_ROWS
            || self
                .lines
                .try_push(self.native_event(stream, line))
                .is_err()
        {
            miss_native(&mut state, stream);
            return written;
        }
        state.summary.native_lost_rows = state.summary.native_lost_rows.saturating_add(gap_rows);
        true
    }

    /// Count a row the tap could not put in the recording's format as lost.
    fn lose(&self) {
        let mut state = self.state.lock();
        if !state.ended {
            state.missed = state.missed.saturating_add(1);
            state.lost = state.lost.saturating_add(1);
        }
    }

    /// Count a row of native `stream` the backend could not put in the format as lost.
    fn lose_native(&self, stream: u32) {
        let mut state = self.state.lock();
        if !state.ended {
            miss_native(&mut state, stream);
        }
    }

    /// The gaps still owed, written past the bound: the recording ends.
    fn owe_gaps(&self, state: &mut WriterState) {
        for (stream, rows) in std::mem::take(&mut state.native_missed) {
            self.lines
                .push_last(self.native_event(stream, native_recording::Line::Gap { rows }));
            state.summary.native_lost_rows = state.summary.native_lost_rows.saturating_add(rows);
        }
        if state.missed > 0 {
            let rows = std::mem::take(&mut state.missed);
            self.lines.push_last(self.row_event(Row::Gap { rows }));
            state.summary.lost_rows = state.summary.lost_rows.saturating_add(rows);
        }
    }

    /// The tap's `end` row, which counts the `lost_rows` the tap lost: written past the bound
    /// after the gaps still owed, counting the stream's losses too.
    fn end(&self, lost_rows: u64) {
        let mut state = self.state.lock();
        if state.ended {
            return;
        }
        self.owe_gaps(&mut state);
        let lost_rows = lost_rows.saturating_add(state.lost);
        self.lines.push_last(self.row_event(Row::End { lost_rows }));
        state.summary.lost_rows = lost_rows;
        state.summary.complete = true;
        state.ended = true;
    }

    /// The tap went: a recording that has no `end` row by now gets none, and still says what it
    /// lost.
    fn close(&self) {
        let mut state = self.state.lock();
        if state.ended {
            return;
        }
        self.owe_gaps(&mut state);
        state.ended = true;
    }

    fn is_ended(&self) -> bool {
        self.state.lock().ended
    }

    fn summary(&self) -> RecordSummary {
        self.state.lock().summary
    }
}

/// Count a row of native `stream` lost.
fn miss_native(state: &mut WriterState, stream: u32) {
    let missed = state.native_missed.entry(stream).or_default();
    *missed = missed.saturating_add(1);
}

/// The most setup lines kept per native stream for a recording that starts later, less those
/// a later one replaced ([`replaces`]).
const PREFIX_ROWS: usize = 64;

/// The forms of a native line a host makes for its recordings (ADR-0215 §5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NativeForms {
    /// With its text kept: a recording asked for `keep_text`.
    pub kept: bool,
    /// With its text redacted.
    pub redacted: bool,
}

/// Where a host's native journal sends its lines for the recordings of the `native` layer
/// (ADR-0288 §11): a host makes one for its backend (`NativeLines::default()`) and attaches it to
/// each runtime it hosts with [`UiRuntime::attach_native_journal`].
///
/// It hands each line to every recording of the layer, and keeps each stream's header and its
/// last 64 setup lines, of those about one state the last alone. A recording started later
/// begins each stream with them, after a `gap` when the bound let some go. The journal calls
/// it on its own thread, so it is shared behind a lock held only to queue or keep a line,
/// never across a waker.
#[derive(Clone, Default)]
pub struct NativeLines(Arc<CrossThreadMutex<NativeFanOut>>);

impl std::fmt::Debug for NativeLines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fan_out = self.0.lock();
        f.debug_struct("NativeLines")
            .field("streams", &fan_out.streams.len())
            .field("readers", &fan_out.readers.len())
            .finish()
    }
}

#[derive(Default)]
struct NativeFanOut {
    streams: BTreeMap<u32, Prefix>,
    readers: Vec<NativeReader>,
}

/// One recording of the `native` layer, as the fan-out sees it.
struct NativeReader {
    queue: Weak<RecordQueue>,
    privacy: Privacy,
}

/// The queues of the layer's recordings, upgraded under the fan-out's lock and dropped after it.
#[derive(Default)]
struct Upgraded {
    /// The recordings still running, with the form each wants; inline up to one runtime's bound.
    live: SmallVec<[(Arc<RecordQueue>, Privacy); MAX_RECORDINGS]>,
    /// The recordings that ended, let go of by the fan-out.
    ended: Vec<Arc<RecordQueue>>,
}

/// What a recording that starts later is given of one stream: its header, the setup lines kept,
/// in both forms, and how many the bound let go.
#[derive(Default)]
struct Prefix {
    header: Option<Box<Forms>>,
    setup: VecDeque<Forms>,
    dropped: u64,
}

/// A line in both its forms.
struct Forms {
    kept: native_recording::Line,
    redacted: native_recording::Line,
}

impl Forms {
    fn of(&self, privacy: Privacy) -> &native_recording::Line {
        match privacy {
            Privacy::KeepText => &self.kept,
            Privacy::Redact => &self.redacted,
        }
    }
}

impl NativeLines {
    /// The forms of the next row that is not a setup row the recordings want now; a host makes
    /// no other.
    #[must_use]
    pub fn wants(&self) -> NativeForms {
        self.with_readers(|_, readers| {
            let mut forms = NativeForms::default();
            for (_, privacy) in &readers.live {
                match privacy {
                    Privacy::KeepText => forms.kept = true,
                    Privacy::Redact => forms.redacted = true,
                }
            }
            forms
        })
    }

    /// The next line of native `stream`, in the forms made. A header or a `setup` line comes in
    /// both forms, and is kept for a recording that starts later.
    pub fn line(
        &self,
        stream: u32,
        setup: bool,
        kept: Option<&native_recording::Line>,
        redacted: Option<&native_recording::Line>,
    ) {
        let woken = self.with_readers(|fan_out, readers| {
            if setup && let (Some(kept), Some(redacted)) = (kept, redacted) {
                fan_out.keep(stream, kept, redacted);
            }
            let mut woken: SmallVec<[Arc<RecordQueue>; MAX_RECORDINGS]> = SmallVec::new();
            for (queue, privacy) in &readers.live {
                let line = match privacy {
                    Privacy::KeepText => kept,
                    Privacy::Redact => redacted,
                };
                if line.is_some_and(|line| queue.push_native(stream, line.clone())) {
                    woken.push(Arc::clone(queue));
                }
            }
            woken
        });
        // Woken with the fan-out let go: a waker is the reader's code.
        for queue in woken {
            queue.lines.wake();
        }
    }

    /// A row of native `stream` the backend could not put in the format was lost: each
    /// recording of the layer has a gap there.
    pub fn lost(&self, stream: u32) {
        self.with_readers(|_, readers| {
            for (queue, _) in &readers.live {
                queue.lose_native(stream);
            }
        });
    }

    /// Runs `work` on the fan-out and its readers' queues, upgraded under its lock, and drops
    /// the queues after the lock is let go: one may be a queue's last reference, whose drop
    /// drops the reader's waker, the reader's code.
    fn with_readers<R>(&self, work: impl FnOnce(&mut NativeFanOut, &Upgraded) -> R) -> R {
        // Declared before the guard, so the queues drop after it on an unwind too.
        let readers;
        let mut fan_out = self.0.lock();
        readers = fan_out.upgrade();
        let result = work(&mut fan_out, &readers);
        drop(fan_out);
        drop(readers);
        result
    }

    /// Adds `queue` to the readers, after queuing it every stream's prefix.
    fn join(&self, queue: &Arc<RecordQueue>, privacy: Privacy) {
        self.with_readers(|fan_out, _| {
            for (&stream, prefix) in &fan_out.streams {
                let Some(header) = &prefix.header else {
                    continue;
                };
                // The stream's rows began before this recording: its header says
                // so, so a reader tells a late join from a malformed recording.
                let mut header = header.of(privacy).clone();
                if let native_recording::Line::Header(header) = &mut header {
                    header.joined_late = true;
                }
                let _ = queue.push_native(stream, header);
                if prefix.dropped > 0 {
                    let _ = queue.push_native(
                        stream,
                        native_recording::Line::Gap {
                            rows: prefix.dropped,
                        },
                    );
                }
                for line in &prefix.setup {
                    let _ = queue.push_native(stream, line.of(privacy).clone());
                }
            }
            fan_out.readers.push(NativeReader {
                queue: Arc::downgrade(queue),
                privacy,
            });
        });
    }
}

impl NativeFanOut {
    /// Lets go of the readers whose recording ended, and upgrades the rest, for
    /// [`NativeLines::with_readers`] to drop after the lock.
    fn upgrade(&mut self) -> Upgraded {
        let mut upgraded = Upgraded::default();
        self.readers.retain(|reader| match reader.queue.upgrade() {
            Some(queue) if !queue.is_ended() => {
                upgraded.live.push((queue, reader.privacy));
                true
            }
            Some(queue) => {
                upgraded.ended.push(queue);
                false
            }
            None => false,
        });
        upgraded
    }

    /// Keeps a header or setup line of `stream` for a recording that starts later.
    fn keep(
        &mut self,
        stream: u32,
        kept: &native_recording::Line,
        redacted: &native_recording::Line,
    ) {
        let prefix = self.streams.entry(stream).or_default();
        let forms = Forms {
            kept: kept.clone(),
            redacted: redacted.clone(),
        };
        if matches!(kept, native_recording::Line::Header(_)) {
            prefix.header = Some(Box::new(forms));
            return;
        }
        if let native_recording::Line::Row(row) = kept {
            prefix.setup.retain(|earlier| {
                !matches!(&earlier.kept, native_recording::Line::Row(earlier)
                    if replaces(row, earlier))
            });
        }
        prefix.setup.push_back(forms);
        if prefix.setup.len() > PREFIX_ROWS {
            // A step goes first: a state's last row is all that is left of it.
            let step = prefix
                .setup
                .iter()
                .position(|line| {
                    !matches!(&line.kept, native_recording::Line::Row(row) if replaces(row, row))
                })
                .unwrap_or(0);
            prefix.setup.remove(step);
            prefix.dropped = prefix.dropped.saturating_add(1);
        }
    }
}

/// Whether a setup `row` leaves `earlier` nothing to tell a recording that starts later: both
/// are about one state and `row` gives the whole of it. A device added or removed gives a
/// step, and a read that failed says nothing of what the last one observed.
fn replaces(row: &native_recording::Row, earlier: &native_recording::Row) -> bool {
    use native_recording::{DisplayRead, PreferenceRead, Row};
    match (row, earlier) {
        (Row::ClickSettings { .. }, Row::ClickSettings { .. })
        | (Row::State { .. }, Row::State { .. }) => true,
        (Row::Preferences { read }, Row::Preferences { read: earlier }) => {
            matches!(read, PreferenceRead::Observed(_))
                || matches!(earlier, PreferenceRead::Failed(_))
        }
        (Row::Displays { read, .. }, Row::Displays { read: earlier, .. }) => {
            matches!(read, DisplayRead::Observed { .. })
                || matches!(earlier, DisplayRead::Failed(_))
        }
        _ => false,
    }
}

/// The tap a recording registers: each row in the recording's format, written to its lease's
/// stream.
struct RecordingTap {
    queue: Arc<RecordQueue>,
    privacy: Privacy,
}

impl InputTap for RecordingTap {
    fn record(&self, record: &InputRecord) {
        let woken = match record {
            InputRecord::End { lost_rows } => {
                self.queue.end(*lost_rows);
                true
            }
            record => match record_to_wire(record, self.privacy) {
                Ok(row) => self.queue.push(row),
                Err(error) => {
                    self.queue.lose();
                    tracing::debug!(%error, "an agent's recording lost a row it cannot hold");
                    false
                }
            },
        };
        if woken {
            self.queue.lines.wake();
        }
    }
}

impl Drop for RecordingTap {
    fn drop(&mut self) {
        self.queue.close();
        self.queue.lines.wake();
    }
}

/// One recording a lease holds. Dropping it removes its tap with no `end` row: the lease's
/// reader went.
pub(crate) struct RecordingHold {
    number: RecordingNumber,
    queue: Arc<RecordQueue>,
    tap: InputTapHandle,
}

impl RecordingHold {
    /// The recording's number in its window.
    pub(super) fn number(&self) -> RecordingNumber {
        self.number
    }

    /// Offer its tap alone the rows the runtime admitted for it, then write its `end` row, and
    /// remove its tap: what it came to. No tap of the application runs (they are offered the
    /// same rows at the next pass), so a close ends a recording before its siblings are
    /// withdrawn and before it answers the requests it leaves.
    pub(super) fn end(self) -> RecordSummary {
        let Self {
            number: _,
            queue,
            tap,
        } = self;
        if let Err(incomplete) = tap.finish_alone() {
            // A subscriber is user code, and a stop is answered after this.
            let _ = flui_foundation::panic::catch(|| {
                tracing::debug!(
                    lost_rows = incomplete.lost_rows,
                    "an agent's recording ended without its end row"
                );
            });
        }
        queue.close();
        queue.summary()
    }
}

/// Why a recording of `params` cannot start, if it cannot.
fn refuse_layers(params: &RecordParams) -> Option<AgentError> {
    if params.layers.is_empty() {
        return Some(AgentError::InvalidArgument {
            reason: "a recording names at least one layer",
        });
    }
    if params.layers.contains(&RecordLayer::Native) && !params.layers.contains(&RecordLayer::Input)
    {
        return Some(AgentError::InvalidArgument {
            reason: "a recording of `native` records `input` too",
        });
    }
    if params
        .layers
        .iter()
        .any(|layer| !matches!(layer, RecordLayer::Input | RecordLayer::Native))
    {
        return Some(AgentError::NotSupported {
            capability: "record",
            reason: "this build records the `input` and `native` layers only",
        });
    }
    None
}

impl UiRuntime {
    /// How many recordings the runtime holds over all its windows' leases, and how many of them
    /// observers' leases hold.
    fn held_recordings(&self) -> (usize, usize) {
        self.presentations
            .iter()
            .filter_map(|state| {
                Self::with_leases(state, |leases| {
                    let mut all = 0;
                    let mut observed = 0;
                    for (holds, _) in leases.each_observed() {
                        all += holds.recordings.len();
                    }
                    for holds in leases.each_observer() {
                        observed += holds.recordings.len();
                    }
                    (all, observed)
                })
            })
            .fold((0, 0), |(all, observed), (a, o)| (all + a, observed + o))
    }

    /// Hands this runtime's recordings of the `native` layer (ADR-0288 §11) the lines of the
    /// host's native journal, which `lines` fans out. A host makes one [`NativeLines`] for its
    /// backend, installs the journal with it before it creates the platform, and attaches it to
    /// each runtime it hosts; a runtime nobody attached refuses a recording of `native`
    /// `not_supported`. Attaching again replaces the fan-out for later recordings.
    pub fn attach_native_journal(&self, lines: &NativeLines) {
        self.native_lines.replace(Some(lines.clone()));
    }
}

impl Serve for method::RecordingStart {
    /// Starts a recording held by the call's lease, writing to its stream (module docs).
    fn serve(ctx: &mut ServeContext<'_, Recording>, params: RecordParams) -> Answer<Recording> {
        if let Some(refused) = refuse_layers(&params) {
            return Answer::Now(Err(refused));
        }
        let runtime = ctx.runtime;
        let native_lines = if params.layers.contains(&RecordLayer::Native) {
            let Some(lines) = runtime.native_lines.borrow().clone() else {
                return Answer::Now(Err(AgentError::NotSupported {
                    capability: "record",
                    reason: "this app journals no native layer: a debug build serving an agent does",
                }));
            };
            Some(lines)
        } else {
            None
        };
        let (all, observed) = runtime.held_recordings();
        if all >= MAX_RECORDINGS
            || (ctx.role == ClientRole::Observer && observed >= MAX_OBSERVER_RECORDINGS)
        {
            return Answer::Now(Err(AgentError::TooManyRecordings));
        }
        let privacy = if params.keep_text {
            Privacy::KeepText
        } else {
            Privacy::Redact
        };
        let clock = match &runtime.clock {
            ClockSource::Manual(_) => rec::Clock::Virtual,
            _ => rec::Clock::Monotonic,
        };
        let Ok(header) = start_to_wire(&runtime.recording_start(), clock, privacy) else {
            return Answer::Now(Err(AgentError::RecordingRefused {
                reason: "the runtime's windows or preferences hold a value the recording \
                         format does not",
            }));
        };
        let tap_refused = || {
            Answer::Now(Err(AgentError::RecordingRefused {
                reason: "the runtime has registered every input tap it can",
            }))
        };
        if !runtime.input_taps.admits_install() {
            return tap_refused();
        }
        let lease = ctx.lease;
        let admitted = UiRuntime::with_leases(ctx.state, |leases| {
            let Some((holds, _)) = leases.observed_mut(lease) else {
                return Err(AgentError::LeaseEnded);
            };
            if holds.recordings.len() >= MAX_LEASE_RECORDINGS {
                return Err(AgentError::TooManyRecordings);
            }
            // Minted after every refusal above, so a refusal spends no number.
            let number = leases
                .next_number()
                .ok_or(AgentError::NumbersSpent { kind: "recording" })?;
            let number = RecordingNumber::new(number);
            let (_, lines) = leases
                .observed_mut(lease)
                .expect("BUG: the lease was found in the table above");
            Ok((number, Arc::clone(lines)))
        });
        let (number, lines) = match admitted {
            Some(Ok(admitted)) => admitted,
            Some(Err(error)) => return Answer::Now(Err(error)),
            None => return Answer::Now(Err(AgentError::PresentationGone)),
        };
        let queue = Arc::new(RecordQueue::new(lines, ctx.window, number));
        // `admits_install` answered above on this thread, and nothing between installs a tap.
        let Ok(tap) = runtime.input_taps.install(RecordingTap {
            queue: Arc::clone(&queue),
            privacy,
        }) else {
            return tap_refused();
        };
        if let Some(native) = &native_lines {
            native.join(&queue, privacy);
        }
        let hold = RecordingHold { number, queue, tap };
        // The table holds it before the answer goes: an answer nobody takes leaves it writing to
        // the lease's stream, listed among the lease's holds.
        let held = UiRuntime::with_leases(ctx.state, |leases| match leases.observed_mut(lease) {
            Some((holds, _)) => {
                holds.recordings.push(hold);
                None
            }
            None => Some(hold),
        });
        if let Some(Some(unheld)) = held {
            drop(unheld);
            return Answer::Now(Err(AgentError::LeaseEnded));
        }
        let recorded_as = ctx.state.window_id().get().get();
        Answer::Now(Ok(Recording::new(ctx.window, number, recorded_as, header)))
    }
}

impl Serve for method::RecordingStop {
    /// Ends one recording of the call's lease with its `end` row and answers what it came to.
    fn serve(
        ctx: &mut ServeContext<'_, RecordSummary>,
        params: RecordStopParams,
    ) -> Answer<RecordSummary> {
        let lease = ctx.lease;
        let taken = UiRuntime::with_leases(ctx.state, |leases| {
            let Some((holds, _)) = leases.observed_mut(lease) else {
                return Err(AgentError::LeaseEnded);
            };
            let at = holds
                .recordings
                .iter()
                .position(|hold| hold.number == params.recording)
                .ok_or(AgentError::UnknownHold {
                    kind: HandleKind::Recording,
                    number: params.recording.get(),
                })?;
            Ok(holds.recordings.remove(at))
        });
        match taken {
            // Ended with the table let go: the tap's last rows run the tap's code alone, and the
            // reader's wake is the reader's.
            Some(Ok(hold)) => Answer::Now(Ok(hold.end())),
            Some(Err(error)) => Answer::Now(Err(error)),
            None => Answer::Now(Err(AgentError::PresentationGone)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::task::{Wake, Waker};

    use crate::recording_wire::Privacy;

    use flui_protocol::events::Event;
    use flui_protocol::native_recording;
    use flui_protocol::record::RecordingNumber;
    use flui_protocol::tree::WindowId;
    use flui_view::__runtime::LeaseLines;

    use super::{NativeForms, NativeLines, RecordQueue};

    /// A reader's waker that records, when it is dropped, whether the fan-out's lock was free.
    struct LockFreeAtDrop {
        lines: NativeLines,
        free: Arc<AtomicBool>,
    }

    #[expect(
        clippy::manual_noop_waker,
        reason = "the waker is a type of its own for its drop, which `Waker::noop` has none of"
    )]
    impl Wake for LockFreeAtDrop {
        fn wake(self: Arc<Self>) {}
    }

    impl Drop for LockFreeAtDrop {
        fn drop(&mut self) {
            let free = self.lines.0.try_lock().is_some();
            self.free.store(free, Ordering::SeqCst);
        }
    }

    /// A recording's queue whose other references go while the fan-out holds it upgraded (the
    /// reader and the owner let go on their threads while the journal writes a row): the queue
    /// drops with the reader's waker after the fan-out's lock is let go.
    #[test]
    fn a_queue_let_go_while_upgraded_drops_its_waker_with_the_fan_out_unlocked() {
        let lines = NativeLines::default();
        let free = Arc::new(AtomicBool::new(false));
        let queue = recording();
        queue.lines.register(&Waker::from(Arc::new(LockFreeAtDrop {
            lines: lines.clone(),
            free: Arc::clone(&free),
        })));
        lines.join(&queue, Privacy::Redact);

        let mut held = Some(queue);
        lines.with_readers(|_, readers| {
            assert_eq!(readers.live.len(), 1, "the recording is upgraded");
            drop(held.take());
        });

        assert!(held.is_none());
        assert!(
            free.load(Ordering::SeqCst),
            "the reader's waker dropped while the fan-out was locked"
        );
    }

    /// A waker that counts its wakes.
    struct CountsWakes(AtomicUsize);

    impl Wake for CountsWakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn line(json: serde_json::Value) -> native_recording::Line {
        serde_json::from_value::<native_recording::Line>(json).expect("a native line")
    }

    fn header() -> native_recording::Line {
        line(serde_json::json!({ "header": {
            "flui_native_recording": 1, "backend": "win32", "provenance": "test",
        } }))
    }

    fn row(notice: &str) -> native_recording::Line {
        line(serde_json::json!({ "row": { "row": "notice", "notice": notice } }))
    }

    /// A recording of window 1, writing to a lease's stream of its own.
    fn recording() -> Arc<RecordQueue> {
        let window = WindowId::nth(1).expect("a non-zero window id");
        let number = RecordingNumber::new(std::num::NonZeroU32::MIN);
        Arc::new(RecordQueue::new(
            Arc::new(LeaseLines::default()),
            window,
            number,
        ))
    }

    /// The native lines a recording wrote to its lease's stream, in order.
    fn native_rows(queue: &RecordQueue) -> Vec<(u32, native_recording::Line)> {
        std::iter::from_fn(|| queue.lines.try_next())
            .filter_map(|event| match event {
                Event::RecordingNativeLine(native) => Some((native.stream, native.line)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_fan_out_reads_only_the_recordings_still_running() {
        let lines = NativeLines::default();
        let kept = recording();
        let redacted = recording();
        lines.join(&kept, Privacy::KeepText);
        lines.join(&redacted, Privacy::Redact);
        assert_eq!(
            lines.wants(),
            NativeForms {
                kept: true,
                redacted: true
            }
        );

        kept.close();
        assert_eq!(
            lines.wants(),
            NativeForms {
                kept: false,
                redacted: true
            },
            "an ended recording wants nothing"
        );
        assert_eq!(
            lines.0.lock().readers.len(),
            1,
            "the ended reader is let go"
        );

        drop(redacted);
        assert_eq!(lines.wants(), NativeForms::default());
        assert!(
            lines.0.lock().readers.is_empty(),
            "the gone reader is let go"
        );
    }

    #[test]
    fn an_ended_queue_let_go_while_upgraded_drops_its_waker_with_the_fan_out_unlocked() {
        let lines = NativeLines::default();
        let free = Arc::new(AtomicBool::new(false));
        let queue = recording();
        queue.lines.register(&Waker::from(Arc::new(LockFreeAtDrop {
            lines: lines.clone(),
            free: Arc::clone(&free),
        })));
        lines.join(&queue, Privacy::Redact);
        queue.close();

        let mut held = Some(queue);
        lines.with_readers(|_, readers| {
            assert_eq!(readers.ended.len(), 1, "the ended recording is upgraded");
            drop(held.take());
        });

        assert!(
            free.load(Ordering::SeqCst),
            "the ended reader's waker dropped while the fan-out was locked"
        );
    }

    #[test]
    fn a_line_is_queued_in_the_form_each_recording_wants_and_wakes_its_reader() {
        let lines = NativeLines::default();
        let wakes = Arc::new(CountsWakes(AtomicUsize::new(0)));
        let queue = recording();
        queue.lines.register(&Waker::from(Arc::clone(&wakes)));
        lines.join(&queue, Privacy::Redact);

        lines.line(3, false, Some(&row("sleep")), Some(&row("wake")));
        assert_eq!(
            wakes.0.load(Ordering::SeqCst),
            1,
            "a queued line wakes its reader"
        );
        lines.line(3, false, Some(&row("session_locked")), None);

        assert_eq!(native_rows(&queue), [(3, row("wake"))]);
        assert_eq!(
            wakes.0.load(Ordering::SeqCst),
            1,
            "only a queued line wakes"
        );
    }

    #[test]
    fn a_lost_line_is_a_gap_before_the_next_line_of_its_stream() {
        let lines = NativeLines::default();
        let queue = recording();
        lines.join(&queue, Privacy::Redact);

        lines.lost(5);
        lines.line(5, false, None, Some(&row("wake")));

        assert_eq!(
            native_rows(&queue),
            [
                (5, native_recording::Line::Gap { rows: 1 }),
                (5, row("wake"))
            ]
        );
    }

    #[test]
    fn a_late_recording_begins_each_stream_with_a_header_from_its_header() {
        let lines = NativeLines::default();
        // Stream 1 kept a setup line before any header, so it has no header to give.
        lines.line(1, true, Some(&row("sleep")), Some(&row("sleep")));
        lines.line(2, true, Some(&header()), Some(&header()));
        let queue = recording();

        lines.join(&queue, Privacy::Redact);

        let rows = native_rows(&queue);
        assert_eq!(
            rows.len(),
            1,
            "only the stream with a header begins: {rows:?}"
        );
        assert_eq!(rows[0].0, 2);
        assert!(matches!(rows[0].1, native_recording::Line::Header(_)));
    }

    #[test]
    fn a_late_recording_begins_with_the_last_of_each_state_and_every_step() {
        let lines = NativeLines::default();
        let at = |row: serde_json::Value| line(serde_json::json!({ "row": row }));
        let clicks = |interval_ns: u64| {
            at(serde_json::json!({
                "row": "click_settings",
                "settings": { "interval_ns": interval_ns, "width": 4.0, "height": 4.0 },
            }))
        };
        let preferences = |text_scale: f64| {
            at(serde_json::json!({
                "row": "preferences", "read": { "observed": { "text_scale": text_scale } },
            }))
        };
        let displays = |revision: u64| {
            at(serde_json::json!({
                "row": "displays", "read": { "observed": { "revision": revision, "displays": [] } },
            }))
        };
        let state = |revision: u64| {
            let native = [
                "sets_title",
                "sets_position",
                "sets_size",
                "sets_constraints",
                "sets_resizable",
                "sets_frame",
                "app_title_bar",
                "minimizes",
                "maximizes",
                "enters_fullscreen",
                "hides",
                "shows",
                "activates",
                "closes",
                "material",
                "reports_presentation",
                "observes_position",
                "observes_minimized",
                "places_at_open",
                "frame_rate_hint",
            ];
            at(serde_json::json!({ "row": "state", "state": {
                "revision": revision,
                "outer": {
                    "position": { "display": 1, "at": [0.0, 0.0] }, "size": [800.0, 600.0],
                },
                "content_size": [800.0, 600.0],
                "mode": "normal",
                "visible": true,
                "occluded": false,
                "focused": true,
                "constraints": {},
                "resizable": true,
                "frame": "system",
                "appearance": "light",
                "safe_area": [0.0, 0.0, 0.0, 0.0],
                "execution": "running",
                "hovered": false,
                "active": true,
                "capabilities": native
                    .into_iter()
                    .map(|name| (name.to_owned(), "native".into()))
                    .collect::<serde_json::Map<_, _>>(),
            } }))
        };
        let failed = |row: &str| {
            at(serde_json::json!({ "row": row, "read": { "failed": { "kind": row } } }))
        };
        let setup = |line: &native_recording::Line| {
            lines.line(3, true, Some(line), Some(line));
        };
        setup(&header());
        setup(&row("sleep"));
        // Each more often than a stream keeps lines.
        for count in 0..100_u32 {
            setup(&clicks(count.into()));
            setup(&failed("preferences"));
            setup(&preferences(1.0 + f64::from(count)));
            setup(&failed("displays"));
            setup(&displays(count.into()));
            setup(&state(count.into()));
            if count == 50 {
                setup(&row("wake"));
            }
        }
        // A failed read leaves what the last one observed, and is told once.
        for _ in 0..100 {
            setup(&failed("preferences"));
            setup(&failed("displays"));
        }
        let queue = recording();

        lines.join(&queue, Privacy::Redact);

        let rows = native_rows(&queue)
            .into_iter()
            .map(|(_, line)| line)
            .collect::<Vec<_>>();
        assert_eq!(
            rows[1..],
            [
                row("sleep"),
                row("wake"),
                clicks(99),
                preferences(100.0),
                displays(99),
                state(99),
                failed("preferences"),
                failed("displays"),
            ]
        );
    }

    #[test]
    fn the_steps_past_the_bound_leave_the_last_of_a_state() {
        let lines = NativeLines::default();
        let clicks = line(serde_json::json!({ "row": {
            "row": "click_settings",
            "settings": { "interval_ns": 1, "width": 4.0, "height": 4.0 },
        } }));
        let step = |device: u64| {
            line(serde_json::json!({ "row": {
                "row": "remove_device", "device": device, "time_ns": 0,
            } }))
        };
        for line in std::iter::once(header())
            .chain(std::iter::once(clicks.clone()))
            .chain((0..100).map(step))
        {
            lines.line(3, true, Some(&line), Some(&line));
        }
        let queue = recording();

        lines.join(&queue, Privacy::Redact);

        let rows = native_rows(&queue)
            .into_iter()
            .map(|(_, line)| line)
            .collect::<Vec<_>>();
        let lost = native_recording::Line::Gap { rows: 37 };
        assert_eq!(rows[1..3], [lost, clicks]);
        assert_eq!(rows[3..], (37..100).map(step).collect::<Vec<_>>());
    }
}
