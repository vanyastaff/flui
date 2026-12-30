//! A window's time line as a client holds it (ADR-0603): the three journals of `perf.read` joined
//! into segments, each with the frame it became and what the engine timed of it.
//!
//! The app joins nothing. A [`TimeLine`] reads the journals of a window whose perf span asked for
//! one (`perf.start` with `timeline`), keeps the place of each, and joins a segment to its epoch
//! by `submitted`, the epoch to its frame number by `settled`, and lays the raster steps and GPU
//! passes of the epoch on the segment. Times are microseconds from the making of the app's time
//! line, on one axis for all three.

mod breakdown;
mod call_tree;
mod file;
mod input;

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use flui_protocol::method::PerfRead;
use flui_protocol::timeline::{
    FrameFact, FrameFactKind, Timeline, TimelineJournal, TimelineParams, WorkEntry, WorkKind,
    WorkSubject,
};
use flui_protocol::tree::WindowId;

pub use self::breakdown::{Breakdown, Longest, LongestStep, Placed, Share, StepShare};
pub use self::call_tree::{CallNode, CallTree};
pub use self::input::{Input, KEPT_INPUTS};
use crate::{Driver, Result};

/// How many bars and steps a [`TimeLine`] keeps: as many as the app's own ring holds events. The
/// engine's steps take of that room, so the oldest work may go a little before the app's does.
pub const KEPT_EVENTS: usize = 262_144;

/// How many steps of the engine one segment keeps.
pub const SEGMENT_STEPS: usize = 4096;

/// How many facts wait for a segment that was not read yet.
const EARLY_FACTS: usize = 4096;

/// How many answers one [`TimeLine::read`] asks a journal for: an app that writes faster than it
/// is read is left to its work, and the next read goes on.
const ANSWERS: usize = 64;

/// One piece of an owner's work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    /// When it began.
    pub began_us: u64,
    /// How long it took, to a tenth of a microsecond.
    pub spent_us: f64,
    /// What was timed.
    pub kind: WorkKind,
    /// How many pieces were open when it began; 255 for that many and more.
    pub depth: u8,
    /// What it was about: the number [`TimeLine::subject`] takes.
    pub subject: u64,
}

impl Bar {
    /// When the work was done.
    #[must_use]
    pub fn ended_us(&self) -> f64 {
        self.began_us as f64 + self.spent_us
    }
}

/// Which of the engine's sets a [`Step`] is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Lane {
    /// A step of the raster, on its thread.
    Raster,
    /// A pass, on the GPU's clock.
    Gpu,
}

/// A raster step or a GPU pass of a segment's frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Which set it is of.
    pub lane: Lane,
    /// Which of the lane's sets of its frame, counted from 0: a frame whose tracks redraw at a tick
    /// has one for each time it was drawn.
    pub set: u32,
    /// The step's name, or the pass's label.
    pub name: Arc<str>,
    /// When it began.
    pub began_us: u64,
    /// How long it took.
    pub spent_us: u64,
}

/// One run of the window's owners, and what became of its frame so far.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Segment {
    /// Counted by the app's time line from 1.
    pub number: u64,
    /// The work, in the order it ended.
    pub bars: Vec<Bar>,
    /// Whether the app has told the last of its events.
    pub is_whole: bool,
    /// Events the app no longer held when they were read.
    pub lost: u64,
    /// The Rust heap held as the segment ended, where the app counts it.
    pub heap_bytes: Option<u64>,
    /// The epoch its frame was handed over under; none for a segment that presented nothing.
    pub epoch: Option<u64>,
    /// The number `window.frame` tells its frame by, once the frame is counted.
    pub frame: Option<u64>,
    /// What the engine timed of its frame, a redraw of it included.
    pub steps: Vec<Step>,
    /// What the GPU held for the window after its frame, where the app's backend counts it and a
    /// client told this time line the frame's event.
    pub gpu_memory_bytes: Option<u64>,
}

impl Segment {
    /// From the start of its first work to the end of its last, the engine's included; `None`
    /// while it has none.
    #[must_use]
    pub fn span_us(&self) -> Option<(f64, f64)> {
        let bars = self
            .bars
            .iter()
            .map(|bar| (bar.began_us as f64, bar.ended_us()));
        let steps = self
            .steps
            .iter()
            .map(|step| (step.began_us as f64, (step.began_us + step.spent_us) as f64));
        bars.chain(steps)
            .reduce(|(began, ended), (from, to)| (began.min(from), ended.max(to)))
    }
}

/// The time line of one window as it was read so far.
///
/// A segment is behind an [`Arc`] that is replaced when something more is learned of it, so a
/// reader that kept the segments of an earlier moment sees which changed by comparing pointers.
#[derive(Debug, Clone)]
pub struct TimeLine {
    window: WindowId,
    origin_us: Option<u64>,
    segments: VecDeque<Arc<Segment>>,
    /// By their numbers, which rise along the journal.
    subjects: Arc<Vec<Arc<WorkSubject>>>,
    /// The segment of each epoch that is still kept.
    epochs: BTreeMap<u64, u64>,
    /// Facts whose segment has not been read yet: the journals are read one after another, so a
    /// fact may come before the events it is about.
    early: VecDeque<FrameFact>,
    /// What was told of frames whose segment is not known yet.
    told_frames: VecDeque<input::ToldFrame>,
    /// The last inputs, their times on the clock of the app's events.
    inputs: VecDeque<Input>,
    /// Events the app told that never came here.
    untold: u64,
    /// The last entry read of the journals of work, frames and subjects.
    read: [Option<u64>; 3],
    /// The bars and the steps of the segments that are kept.
    events: usize,
    /// The newest epoch of a segment that is kept no longer: epochs rise along the segments, so a
    /// fact of that epoch or an earlier one that no kept segment has is about nothing here.
    forgotten: Option<u64>,
    dropped: u64,
}

/// The subject numbered `number` among `subjects`, which are in the order of their numbers as
/// [`TimeLine::subjects`] holds them.
#[must_use]
pub fn subject_of(subjects: &[Arc<WorkSubject>], number: u64) -> Option<&WorkSubject> {
    let at = subjects
        .binary_search_by_key(&number, |subject| subject.seq)
        .ok()?;
    subjects.get(at).map(|subject| &**subject)
}

/// The place of `journal` among the three; `None` for one this build does not know.
const fn place(journal: TimelineJournal) -> Option<usize> {
    match journal {
        TimelineJournal::Work => Some(0),
        TimelineJournal::Frames => Some(1),
        TimelineJournal::Subjects => Some(2),
        _ => None,
    }
}

impl TimeLine {
    /// The time line of `window`, with nothing read yet.
    #[must_use]
    pub fn of(window: WindowId) -> Self {
        Self {
            window,
            origin_us: None,
            segments: VecDeque::new(),
            subjects: Arc::default(),
            epochs: BTreeMap::new(),
            early: VecDeque::new(),
            told_frames: VecDeque::new(),
            inputs: VecDeque::new(),
            untold: 0,
            read: [None; 3],
            events: 0,
            forgotten: None,
            dropped: 0,
        }
    }

    /// The window it is of.
    #[must_use]
    pub const fn window(&self) -> WindowId {
        self.window
    }

    /// The making of the app's time line in microseconds on the clock of `window.frame`'s times,
    /// once an answer told it.
    #[must_use]
    pub const fn origin_us(&self) -> Option<u64> {
        self.origin_us
    }

    /// The segments that are kept, oldest first.
    pub fn segments(&self) -> impl ExactSizeIterator<Item = &Arc<Segment>> + DoubleEndedIterator {
        self.segments.iter()
    }

    /// What the events that name `number` are about, once the journal of subjects told it.
    #[must_use]
    pub fn subject(&self, number: u64) -> Option<&WorkSubject> {
        subject_of(&self.subjects, number)
    }

    /// Every subject read so far, in the order of their numbers; replaced when one more is read.
    /// [`subject_of`] finds one in it.
    #[must_use]
    pub const fn subjects(&self) -> &Arc<Vec<Arc<WorkSubject>>> {
        &self.subjects
    }

    /// Entries the app dropped before they were read.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The entry of `journal` that was read last, which the next read asks to come after.
    #[must_use]
    pub const fn read_of(&self, journal: TimelineJournal) -> Option<u64> {
        match place(journal) {
            Some(place) => self.read[place],
            None => None,
        }
    }

    /// Reads what the three journals hold since the last read, and says whether anything came.
    /// The subjects are read last, so that every event read here has its name.
    ///
    /// # Errors
    ///
    /// What `perf.read` fails with: the lease holds no span that asked for a time line, or the
    /// window is gone.
    pub fn read(&mut self, driver: &mut Driver) -> Result<bool> {
        let mut came = false;
        for journal in [
            TimelineJournal::Work,
            TimelineJournal::Frames,
            TimelineJournal::Subjects,
        ] {
            for _ in 0..ANSWERS {
                let mut params = TimelineParams::new(self.window, journal);
                params.since = self.read_of(journal);
                if !self.take(journal, driver.call::<PerfRead>(params)?) {
                    break;
                }
                came = true;
            }
        }
        Ok(came)
    }

    /// Takes what the app answered of `journal`, and says whether it answered any entry: one that
    /// did may have more.
    pub fn take(&mut self, journal: TimelineJournal, answer: Timeline) -> bool {
        let Timeline {
            work,
            frames,
            subjects,
            dropped,
            origin_us,
            ..
        } = answer;
        self.origin_us = Some(origin_us);
        self.dropped += dropped;
        let last = match journal {
            TimelineJournal::Work => {
                let last = work.last().map(|entry| entry.seq);
                for entry in work {
                    self.add(entry);
                }
                self.learn_early();
                last
            }
            TimelineJournal::Frames => {
                let last = frames.last().map(|fact| fact.seq);
                for fact in frames {
                    if !self.apply(&fact) {
                        self.early.push_back(fact);
                    }
                }
                while self.early.len() > EARLY_FACTS {
                    self.early.pop_front();
                }
                last
            }
            TimelineJournal::Subjects => {
                let last = subjects.last().map(|subject| subject.seq);
                if !subjects.is_empty() {
                    let known = Arc::make_mut(&mut self.subjects);
                    for subject in subjects {
                        // A journal answers in the order of its numbers; one that came again,
                        // as after a read that failed halfway, is known already.
                        if known.last().is_none_or(|last| last.seq < subject.seq) {
                            known.push(Arc::new(subject));
                        }
                    }
                }
                last
            }
            _ => None,
        };
        if let (Some(last), Some(place)) = (last, place(journal)) {
            self.read[place] = Some(last);
        }
        last.is_some()
    }

    /// Puts the events of `entry` into their segment.
    fn add(&mut self, entry: WorkEntry) {
        let WorkEntry {
            segment: number,
            last,
            lost,
            heap_bytes,
            began_us,
            spent_us,
            kind,
            depth,
            subject,
            ..
        } = entry;
        let is_open = self
            .segments
            .back()
            .is_some_and(|segment| segment.number == number);
        if !is_open {
            self.segments.push_back(Arc::new(Segment {
                number,
                ..Segment::default()
            }));
        }
        let Some(segment) = self.segments.back_mut() else {
            return;
        };
        let segment = Arc::make_mut(segment);
        segment.is_whole = last;
        segment.lost += u64::from(lost);
        segment.heap_bytes = heap_bytes.or(segment.heap_bytes);
        let before = segment.bars.len();
        // The lists have one length; an answer where they do not is read as far as all reach.
        let events = began_us
            .into_iter()
            .zip(spent_us)
            .zip(kind)
            .zip(depth)
            .zip(subject);
        segment.bars.extend(
            events.map(|((((began_us, spent_us), kind), depth), subject)| Bar {
                began_us,
                // A time that is no number, or below none, is none.
                spent_us: spent_us.max(0.0),
                kind,
                depth,
                subject,
            }),
        );
        self.events += segment.bars.len() - before;
        self.forget_the_oldest();
    }

    /// Lets the oldest segments go while more than [`KEPT_EVENTS`] bars and steps are kept. The
    /// newest stays whatever its length.
    fn forget_the_oldest(&mut self) {
        while self.events > KEPT_EVENTS && self.segments.len() > 1 {
            let Some(gone) = self.segments.pop_front() else {
                break;
            };
            self.events -= gone.bars.len() + gone.steps.len();
            self.forget_the_inputs_before(&gone);
            if let Some(epoch) = gone.epoch {
                self.epochs.remove(&epoch);
                self.forgotten = self.forgotten.max(Some(epoch));
            }
        }
    }

    /// Tries again the facts that came before their segment.
    fn learn_early(&mut self) {
        for _ in 0..self.early.len() {
            let Some(fact) = self.early.pop_front() else {
                break;
            };
            if !self.apply(&fact) {
                self.early.push_back(fact);
            }
        }
    }

    /// Writes `fact` on its segment and answers `true`, or `false` where the segment may still
    /// come. A fact of a segment that is kept no longer is about nothing here, and is done with:
    /// its number is behind the oldest kept, or its epoch is no later than the newest forgotten.
    fn apply(&mut self, fact: &FrameFact) -> bool {
        let number = match (fact.kind, fact.segment) {
            (FrameFactKind::Submitted, Some(segment)) => segment,
            (FrameFactKind::Submitted, None) => return true,
            _ => match self.epochs.get(&fact.epoch) {
                Some(&segment) => segment,
                None => return self.forgotten >= Some(fact.epoch),
            },
        };
        let newest = self.segments.back().map_or(0, |segment| segment.number);
        if number > newest {
            return false;
        }
        // Numbers rise along the segments.
        let Ok(at) = self
            .segments
            .binary_search_by_key(&number, |segment| segment.number)
        else {
            // The only fact that names a segment by its number is the one that gives its epoch.
            self.forgotten = self.forgotten.max(Some(fact.epoch));
            return true;
        };
        let segment = Arc::make_mut(&mut self.segments[at]);
        match fact.kind {
            FrameFactKind::Submitted => {
                segment.epoch = Some(fact.epoch);
                self.epochs.insert(fact.epoch, number);
            }
            FrameFactKind::Settled => {
                segment.frame = fact.frame.or(segment.frame);
                let held = fact.frame.and_then(|frame| self.told_of_frame(frame));
                if held.is_some() {
                    Arc::make_mut(&mut self.segments[at]).gpu_memory_bytes = held;
                }
            }
            FrameFactKind::Steps | FrameFactKind::Passes => {
                let lane = if fact.kind == FrameFactKind::Steps {
                    Lane::Raster
                } else {
                    Lane::Gpu
                };
                // A frame that tracks redraw at every tick gets a set at each, with no segment
                // between them: past its room the later ones are not kept.
                let mut drawn = segment.steps.iter().rev();
                let last = drawn.find(|step| step.lane == lane);
                let set = last.map_or(0, |last| last.set + 1);
                let room = SEGMENT_STEPS.saturating_sub(segment.steps.len());
                let before = segment.steps.len();
                segment
                    .steps
                    .extend(fact.spans.iter().take(room).map(|span| Step {
                        lane,
                        set,
                        name: span.name.as_str().into(),
                        began_us: span.began_us,
                        spent_us: span.spent_us,
                    }));
                self.events += segment.steps.len() - before;
                self.forget_the_oldest();
            }
            // A fact this build does not know says nothing it can hold.
            _ => {}
        }
        true
    }
}
