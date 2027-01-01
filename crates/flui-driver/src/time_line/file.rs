//! The file of a time line: a trace of Chrome's trace event format, which `ui.perfetto.dev` and
//! `chrome://tracing` open too (ADR-0625).
//!
//! What is known stands on the event it is about, and what those viewers alone need (the names
//! of the tracks, the counters) is passed over by a reading. A viewer nests the events of a track
//! by their times, which the app tells in whole microseconds: two small pieces of work that ran one
//! after the other in the same one would be drawn as one in the other. So a bar is drawn from where
//! the one before it ended and within the one that held it, and what was measured stands in its
//! arguments wherever that is another number.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;

use flui_protocol::input::{DeviceClass, InputKind};
use flui_protocol::timeline::{WorkKind, WorkSubject};
use flui_protocol::tree::WindowId;
use serde::de::value::StrDeserializer;
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::error::Category;
use serde_json::value::RawValue;

use super::breakdown::places;
use super::step_names::StepNames;
use super::{Bar, Input, Lane, Segment, Step, TimeLine, subject_of};
use crate::{Error, Result};

/// The form of the file. One that means something else by what it says has another number.
const FORM: u32 = 1;

/// The largest file that is read, in bytes: several times what a full time line takes.
const LARGEST: u64 = 512 * 1024 * 1024;

/// The tracks, in the order they are shown.
#[derive(Debug, Clone, Copy)]
enum Track {
    Frames = 1,
    Input,
    Work,
    Raster,
    Gpu,
}

impl Track {
    const ALL: [Self; 5] = [
        Self::Frames,
        Self::Input,
        Self::Work,
        Self::Raster,
        Self::Gpu,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Frames => "Frames",
            Self::Input => "Input",
            Self::Work => "Work",
            Self::Raster => "Raster",
            Self::Gpu => "GPU",
        }
    }
}

/// The file as it is read: its events are taken in one after another, and none is kept.
#[derive(Deserialize)]
struct Trace {
    #[serde(rename = "otherData")]
    about: About,
    #[serde(rename = "traceEvents")]
    events: Reading,
}

/// What the file says of the whole time line.
#[derive(Serialize, Deserialize)]
struct About {
    flui_time_line: u32,
    window: WindowId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin_us: Option<u64>,
    /// What the display gave the window for its next frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period_us: Option<u64>,
    dropped: u64,
    untold: u64,
}

/// An event as it is read; its arguments are read by its category.
#[derive(Deserialize)]
struct TraceEvent<'a> {
    #[serde(borrow)]
    name: Cow<'a, str>,
    #[serde(default, borrow)]
    cat: Cow<'a, str>,
    #[serde(default)]
    ts: f64,
    #[serde(default)]
    dur: f64,
    #[serde(default, borrow)]
    args: Option<&'a RawValue>,
}

/// An event as it is written.
#[derive(Serialize)]
struct Tell<'a, A> {
    name: &'a str,
    cat: &'a str,
    ph: &'a str,
    ts: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    dur: Option<f64>,
    pid: u32,
    tid: u32,
    args: A,
}

/// What a segment became.
#[derive(Serialize, Deserialize)]
struct OfSegment {
    segment: u64,
    is_whole: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    epoch: Option<u64>,
    #[serde(default)]
    lost: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    heap_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gpu_memory_bytes: Option<u64>,
    /// Whether nobody knows that it presented nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    may_have_been_submitted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lacks_passes: bool,
    #[serde(default)]
    sets: [u32; 2],
}

/// What a bar was of.
#[derive(Serialize, Deserialize)]
struct OfBar<'a> {
    segment: u64,
    /// Its place among the bars of the segment.
    nth: u64,
    depth: u8,
    subject: u64,
    #[serde(default, borrow, skip_serializing_if = "Option::is_none")]
    created_at: Option<Cow<'a, str>>,
    /// Whether its subject was not learned, and the name is none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_unknown: bool,
    /// When it began, where it is drawn from another microsecond.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    began_us: Option<u64>,
    /// How long it took, where it is drawn shorter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spent_us: Option<f64>,
}

/// What a step of the engine was of.
#[derive(Serialize, Deserialize)]
struct OfStep {
    segment: u64,
    set: u32,
}

/// What an input was.
#[derive(Serialize, Deserialize)]
struct OfInput {
    seq: u64,
    device: DeviceClass,
    kind: InputKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame: Option<u64>,
}

/// The categories of the events that are no work of the owners, whose own are the names of
/// [`WorkKind`].
const OF_SEGMENT: &str = "frame";
const OF_INPUT: &str = "input";
const OF_RASTER: &str = "raster";
const OF_GPU: &str = "gpu";

/// The file as it is written, one event on a line.
struct Writer {
    file: String,
}

impl Writer {
    fn new(about: &About) -> Self {
        let mut file = String::from("{\"displayTimeUnit\":\"ms\",\"otherData\":");
        file.push_str(&json(about));
        file.push_str(",\"traceEvents\":[");
        let mut writer = Self { file };
        writer.line(&serde_json::json!({
            "name": "process_name", "ph": "M", "pid": 1, "args": { "name": "FLUI" },
        }));
        for track in Track::ALL {
            let tid = track as u32;
            writer.line(&serde_json::json!({
                "name": "thread_name", "ph": "M", "pid": 1, "tid": tid,
                "args": { "name": track.name() },
            }));
            writer.line(&serde_json::json!({
                "name": "thread_sort_index", "ph": "M", "pid": 1, "tid": tid,
                "args": { "sort_index": tid },
            }));
        }
        writer
    }

    fn line(&mut self, event: &impl Serialize) {
        if !self.file.ends_with('[') {
            self.file.push(',');
        }
        self.file.push('\n');
        self.file.push_str(&json(event));
    }

    /// Something that went on from `ts` for `dur` microseconds.
    fn span(
        &mut self,
        track: Track,
        (name, cat): (&str, &str),
        (ts, dur): (f64, f64),
        args: impl Serialize,
    ) {
        self.line(&Tell {
            name,
            cat,
            ph: "X",
            ts,
            dur: Some(dur),
            pid: 1,
            tid: track as u32,
            args,
        });
    }

    /// How much was held at `ts`, as a curve for the viewers.
    fn counter(&mut self, name: &str, ts: f64, bytes: u64) {
        self.line(&serde_json::json!({
            "name": name, "ph": "C", "ts": ts, "pid": 1, "args": { "bytes": bytes },
        }));
    }

    fn done(mut self) -> Vec<u8> {
        self.file.push_str("\n]}\n");
        self.file.into_bytes()
    }
}

/// `value` as JSON.
fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("BUG: plain fields and string keys always make JSON")
}

/// A time in nanoseconds as the file has it.
fn in_us(ns: u64) -> f64 {
    ns as f64 / 1000.0
}

/// From when to when each of the bars of `segment` is drawn, in nanoseconds, the first of them from
/// `free` on: after the one before it, within the one that held it, and never for no time at all,
/// since a viewer puts one that took none into the next.
fn drawn(segment: &Segment, free: u64) -> Vec<(u64, u64)> {
    let places = places(&segment.bars);
    // The shortest a bar can be drawn, with room for those it held, and what of that is still to be
    // given to them. One ends after those it held, and so stands after them.
    let mut least = vec![1; places.len()];
    let mut owed = vec![0; places.len()];
    for (at, place) in places.iter().enumerate() {
        if let Some(holder) = place.holder {
            least[holder] += least[at];
            owed[holder] += least[at];
        }
    }
    let mut drawn = vec![(0, 0); places.len()];
    // Where the next bar that a bar holds may begin, and where the next that none holds.
    let mut free_in = vec![0; places.len()];
    let mut free = free;
    for placed in segment.in_order() {
        let (at, bar) = (placed.bar, segment.bars[placed.bar]);
        let holder = places[at].holder;
        let (from, to) = match holder {
            Some(holder) => {
                owed[holder] -= least[at];
                (free_in[holder], drawn[holder].1 - owed[holder])
            }
            None => (free, u64::MAX),
        };
        // Past the last time there is they are drawn over one another.
        let latest = to - least[at];
        let began = bar.began_us.saturating_mul(1000);
        let began = began.clamp(from.min(latest), latest);
        // A cast of a time that is no number is 0, and of one past all others the last there is.
        let spent = (bar.spent_us * 1000.0).round() as u64;
        let ended = began.saturating_add(spent.max(least[at])).min(to);
        drawn[at] = (began, ended);
        free_in[at] = began;
        match holder {
            Some(holder) => free_in[holder] = ended,
            None => free = ended,
        }
    }
    drawn
}

/// From when on the next piece of each track may be drawn, in nanoseconds.
#[derive(Default)]
struct Free {
    work: u64,
    raster: u64,
    gpu: u64,
}

impl TimeLine {
    /// The file of this time line, which [`open`](Self::open) reads back as it is and
    /// `ui.perfetto.dev` opens too: a trace of Chrome's trace event format.
    ///
    /// It names the types of the app's views and where in its sources each was created; a subject that no
    /// kept bar is about is left out.
    #[must_use]
    pub fn to_file(&self) -> Vec<u8> {
        let mut file = Writer::new(&About {
            flui_time_line: FORM,
            window: self.window,
            origin_us: self.origin_us,
            period_us: self.period_us,
            dropped: self.dropped,
            untold: self.untold,
        });
        for input in self.inputs() {
            file.line(&Tell {
                name: input.kind.name(),
                cat: OF_INPUT,
                ph: "i",
                ts: input.began_us as f64,
                dur: None,
                pid: 1,
                tid: Track::Input as u32,
                args: OfInput {
                    seq: input.seq,
                    device: input.device,
                    kind: input.kind,
                    frame: input.frame,
                },
            });
        }
        let mut free = Free::default();
        for segment in &self.segments {
            self.tell_segment(&mut file, segment, &mut free);
        }
        file.done()
    }

    /// Writes `segment`, drawn from where the tracks are `free`.
    fn tell_segment(&self, file: &mut Writer, segment: &Segment, free: &mut Free) {
        let number = segment.number;
        let drawn = drawn(segment, free.work);
        let from = drawn.iter().map(|(from, _)| *from).min();
        let from = from.unwrap_or(free.work);
        let to = drawn.iter().map(|(_, to)| *to).max();
        // One with no work stands where it was.
        let to = to.unwrap_or_else(|| free.work.saturating_add(1));
        free.work = to;
        let mut name = String::new();
        let _ = match segment.frame {
            Some(frame) => write!(name, "Frame {frame}"),
            None => write!(name, "Segment {number}"),
        };
        file.span(
            Track::Frames,
            (&name, OF_SEGMENT),
            (in_us(from), in_us(to - from)),
            OfSegment {
                segment: number,
                is_whole: segment.is_whole,
                frame: segment.frame,
                epoch: segment.epoch,
                lost: segment.lost,
                heap_bytes: segment.heap_bytes,
                gpu_memory_bytes: segment.gpu_memory_bytes,
                may_have_been_submitted: self.may_have_been_submitted(segment),
                lacks_passes: segment.lacks_passes,
                sets: segment.sets,
            },
        );
        for placed in segment.in_order() {
            let (bar, (from, to)) = (segment.bars[placed.bar], drawn[placed.bar]);
            let subject = subject_of(&self.subjects, bar.subject);
            let name = subject.map_or(UNKNOWN, |subject| subject.name.as_str());
            let (ts, dur) = (in_us(from), in_us(to - from));
            file.span(
                Track::Work,
                (name, bar.kind.name()),
                (ts, dur),
                OfBar {
                    segment: number,
                    nth: placed.bar as u64,
                    depth: bar.depth,
                    subject: bar.subject,
                    is_unknown: subject.is_none(),
                    created_at: subject
                        .and_then(|subject| subject.created_at.as_deref())
                        .map(Cow::Borrowed),
                    began_us: (began_of(ts) != bar.began_us).then_some(bar.began_us),
                    spent_us: (dur != bar.spent_us).then_some(bar.spent_us),
                },
            );
        }
        for step in &segment.steps {
            let (track, cat, free) = match step.lane {
                Lane::Raster => (Track::Raster, OF_RASTER, &mut free.raster),
                Lane::Gpu => (Track::Gpu, OF_GPU, &mut free.gpu),
            };
            // One that began in the microsecond the one before it ended in stands after it.
            let began = step.began_us.saturating_mul(1000);
            let is_beside = (began..began.saturating_add(1000)).contains(free);
            let from = if is_beside { *free } else { began };
            let spent = step.spent_us.saturating_mul(1000).max(1);
            *free = from.saturating_add(spent);
            file.span(
                track,
                (&step.name, cat),
                (in_us(from), in_us(spent)),
                OfStep {
                    segment: number,
                    set: step.set,
                },
            );
        }
        for (name, bytes) in [
            ("Rust heap", segment.heap_bytes),
            ("GPU memory", segment.gpu_memory_bytes),
        ] {
            if let Some(bytes) = bytes {
                file.counter(name, in_us(to), bytes);
            }
        }
    }

    /// The time line in the file at `path`, as [`to_file`](Self::to_file) wrote it.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the file cannot be read; [`Error::Unreadable`] for one that is no time
    /// line of FLUI's, is damaged, is of a later form or is larger than any time line.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let file = File::open(path)?;
        let check = |length: u64| {
            let too_large = Error::unreadable(path, "it is larger than any time line");
            if length > LARGEST {
                Err(too_large)
            } else {
                Ok(())
            }
        };
        check(file.metadata()?.len())?;
        let mut told = Vec::new();
        // A pipe has no length of its own.
        file.take(LARGEST + 1).read_to_end(&mut told)?;
        check(told.len() as u64)?;
        Self::of_file(&told).map_err(|why| Error::unreadable(path, why))
    }

    /// The time line that the file `told` holds, or why it holds none.
    fn of_file(told: &[u8]) -> Result<Self, String> {
        /// What any file of a time line says, whatever its form.
        #[derive(Deserialize)]
        struct Any {
            #[serde(rename = "otherData")]
            about: Form,
        }
        #[derive(Deserialize)]
        struct Form {
            flui_time_line: u32,
        }
        let form = serde_json::from_slice::<Any>(told)
            .map_err(|why| match why.classify() {
                Category::Data => format!("it is no time line saved by `flui inspect`: {why}"),
                _ => format!("it is damaged: {why}"),
            })?
            .about
            .flui_time_line;
        if form != FORM {
            return Err(format!(
                "its form is {form}, and this build reads {FORM}: open it with the FLUI that saved it"
            ));
        }
        let Trace { about, events } =
            serde_json::from_slice(told).map_err(|why| format!("it is damaged: {why}"))?;
        Ok(events.done(&about))
    }
}

/// What a bar is called whose subject was not learned.
const UNKNOWN: &str = "unknown";

/// The microsecond that a bar drawn from `ts` began in.
fn began_of(ts: f64) -> u64 {
    ts as u64
}

/// The time `us` where it is one: a number from 0 up.
fn time(us: f64) -> Result<f64, String> {
    if us.is_finite() && us >= 0.0 {
        Ok(us)
    } else {
        Err(format!("{us} is no time"))
    }
}

/// The arguments of `event`.
fn args<'a, A: Deserialize<'a>>(event: &TraceEvent<'a>) -> Result<A, String> {
    let args = event.args.ok_or("it has no arguments")?;
    serde_json::from_str(args.get()).map_err(|why| why.to_string())
}

/// A file as far as it was read.
#[derive(Default)]
struct Reading {
    /// Each segment by its number, its bars with their places among them.
    segments: BTreeMap<u64, (Segment, Vec<(u64, Bar)>)>,
    subjects: BTreeMap<u64, Arc<WorkSubject>>,
    step_names: StepNames,
    /// Their times from the making of the time line.
    inputs: Vec<Input>,
}

impl<'de> Deserialize<'de> for Reading {
    fn deserialize<D: Deserializer<'de>>(events: D) -> Result<Self, D::Error> {
        struct Events;
        impl<'de> Visitor<'de> for Events {
            type Value = Reading;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of events")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut events: A) -> Result<Reading, A::Error> {
                let mut read = Reading::default();
                while let Some(event) = events.next_element::<TraceEvent<'de>>()? {
                    read.take(&event).map_err(|why| {
                        de::Error::custom(format_args!("the event `{}`: {why}", event.name))
                    })?;
                }
                Ok(read)
            }
        }
        events.deserialize_seq(Events)
    }
}

impl Reading {
    /// Takes in `event`; one for the viewers alone has no category.
    fn take(&mut self, event: &TraceEvent<'_>) -> Result<(), String> {
        if event.cat.is_empty() {
            return Ok(());
        }
        let (ts, dur) = (time(event.ts)?, time(event.dur)?);
        match &*event.cat {
            OF_INPUT => {
                let of: OfInput = args(event)?;
                self.inputs.push(Input {
                    seq: of.seq,
                    device: of.device,
                    kind: of.kind,
                    began_us: ts as u64,
                    frame: of.frame,
                });
            }
            OF_SEGMENT => {
                let of: OfSegment = args(event)?;
                let (segment, _) = self.segment(of.segment);
                segment.is_whole = of.is_whole;
                segment.frame = of.frame;
                segment.epoch = of.epoch;
                segment.lost = of.lost;
                segment.heap_bytes = of.heap_bytes;
                segment.gpu_memory_bytes = of.gpu_memory_bytes;
                segment.may_have_been_submitted = of.may_have_been_submitted;
                segment.lacks_passes = of.lacks_passes;
                segment.sets = of.sets;
            }
            cat @ (OF_RASTER | OF_GPU) => {
                let of: OfStep = args(event)?;
                let lane = if cat == OF_RASTER {
                    Lane::Raster
                } else {
                    Lane::Gpu
                };
                let step = Step {
                    lane,
                    set: of.set,
                    name: self.step_names.keep(&event.name),
                    began_us: ts as u64,
                    spent_us: dur as u64,
                };
                self.segment(of.segment).0.steps.push(step);
            }
            cat => {
                let kind = StrDeserializer::<de::value::Error>::new(cat);
                let kind = WorkKind::deserialize(kind).map_err(|why| why.to_string())?;
                let of: OfBar<'_> = args(event)?;
                let bar = Bar {
                    began_us: of.began_us.unwrap_or_else(|| began_of(ts)),
                    spent_us: time(of.spent_us.unwrap_or(dur))?,
                    kind,
                    depth: of.depth,
                    subject: of.subject,
                };
                self.segment(of.segment).1.push((of.nth, bar));
                if !of.is_unknown {
                    self.subjects.entry(of.subject).or_insert_with(|| {
                        let created_at = of.created_at.map(Cow::into_owned);
                        Arc::new(WorkSubject::new(of.subject, &*event.name, created_at))
                    });
                }
            }
        }
        Ok(())
    }

    fn segment(&mut self, number: u64) -> &mut (Segment, Vec<(u64, Bar)>) {
        self.segments.entry(number).or_insert_with(|| {
            let segment = Segment {
                number,
                ..Segment::default()
            };
            (segment, Vec::new())
        })
    }

    /// The time line that was read.
    fn done(self, about: &About) -> TimeLine {
        let mut read = TimeLine::of(about.window);
        read.origin_us = about.origin_us;
        read.period_us = about.period_us;
        read.step_names = self.step_names;
        read.dropped = about.dropped;
        read.untold = about.untold;
        read.subjects = Arc::new(self.subjects.into_values().collect());
        let origin_us = about.origin_us.unwrap_or_default();
        read.inputs = (self.inputs.into_iter())
            .map(|input| Input {
                began_us: input.began_us.saturating_add(origin_us),
                ..input
            })
            .collect();
        for (number, (mut segment, mut bars)) in self.segments {
            bars.sort_by_key(|(nth, _)| *nth);
            segment.bars = bars.into_iter().map(|(_, bar)| bar).collect();
            read.events += segment.bars.len() + segment.steps.len();
            if let Some(epoch) = segment.epoch {
                read.epochs.insert(epoch, number);
            }
            read.segments.push_back(Arc::new(segment));
        }
        read
    }
}
