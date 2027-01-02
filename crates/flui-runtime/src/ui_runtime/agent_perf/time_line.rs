//! The time line of a window's frames while a perf span of it asked for one (ADR-0603).
//!
//! The spans that asked hold the time line, and the window's agent slot holds it weakly: the
//! first asking span makes it, a later one joins the one there is, and it goes with the last of
//! them. The window's build owner and pipeline owner write to its track of work while it lives,
//! and the frame path tells it where a segment ended and what became of the frame
//! ([`FrameFact`], through [`AgentSide::frame_fact`](super::super::AgentSide::frame_fact)).
//!
//! Nothing here joins a segment to a frame: each fact is one entry of a journal, written when the
//! app learned it, and a reader joins them (`flui_protocol::timeline`).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use flui_foundation::work_track::{self, SubjectId, SubjectKey, WorkTrack};
use flui_foundation::{FrameEpoch, FrameTiming, GpuPassTimes, RasterSteps};
use flui_protocol::framing::MAX_LINE;
use flui_protocol::timeline::{
    FrameFact as ToldFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, TimelineParams,
    WorkEntry, WorkKind, WorkSubject,
};
use flui_rendering::pipeline::PipelineOwner;
use flui_view::__runtime::BuildOwner;
use web_time::{Duration, Instant};

use super::super::agent_events::{clock_us, us};
use crate::presentation::PresentationState;

/// The events a window's track of work holds: 4 MiB.
const TRACK_EVENTS: usize = 262_144;

/// The most facts about frames a time line keeps, and the most redraws beside them, whatever segments
/// the track holds.
const FACTS_KEPT: usize = TRACK_EVENTS;

/// The most raster steps and GPU passes those facts keep.
const SPANS_KEPT: usize = 262_144;

/// How many facts of segments that are gone leave as one is added: more than a segment has, so that
/// they leave faster than they come.
const LEAVING: usize = 8;

/// How many entries a read answers when `max_entries` is absent.
const DEFAULT_ENTRIES: usize = 64;

/// The most entries a read answers, whatever `max_entries` asks for.
const MAX_ENTRIES: usize = 256;

/// The bytes of entries an answer holds before it ends: half of the protocol's longest line.
const ANSWER_BYTES: usize = MAX_LINE / 2;

/// What an event of `work` takes of an answer at most: five numbers and a name of a kind, with
/// their commas.
const EVENT_BYTES: usize = 56;

/// What a step or a pass takes of an answer beside its name.
const SPAN_BYTES: usize = 64;

/// What an entry takes of an answer beside its events, spans and names.
const ENTRY_BYTES: usize = 128;

/// What the frame path learned about a frame of a window.
#[derive(Debug)]
pub(crate) enum FrameFact {
    /// The owners' run for a frame begins.
    SegmentBegan,
    /// What the owners painted begins to be made the scene that is shown.
    SceneBegan,
    /// The scene is made, or its patch was refused.
    SceneEnded,
    /// The run ended, whatever came of it.
    SegmentEnded,
    /// The frame of the last segment was handed to its sink under this epoch.
    Submitted(FrameEpoch),
    /// The frame of an epoch was counted as the window's frame of this number.
    Settled(FrameEpoch, u64),
    /// The raster steps or the GPU passes of a frame.
    Timed(FrameTiming),
    /// Timing sets evicted by the engine's inbox before the owner drained them (ADR-0603 §3).
    TimingsDropped(u64),
}

/// A fact as the journal keeps it.
#[derive(Debug)]
enum JournalFact {
    Submitted { segment: u64, epoch: FrameEpoch },
    Settled { epoch: FrameEpoch, frame: u64 },
    Steps(RasterSteps),
    Passes(GpuPassTimes),
}

impl JournalFact {
    /// How many steps or passes the fact holds, and the bytes of their names.
    fn spans(&self) -> (usize, usize) {
        match self {
            Self::Submitted { .. } | Self::Settled { .. } => (0, 0),
            Self::Steps(steps) => (
                steps.spans.len(),
                steps.spans.iter().map(|span| span.step.name().len()).sum(),
            ),
            Self::Passes(passes) => (
                passes.passes.len(),
                passes.passes.iter().map(|pass| pass.label.len()).sum(),
            ),
        }
    }

    fn epoch(&self) -> FrameEpoch {
        match self {
            Self::Submitted { epoch, .. } | Self::Settled { epoch, .. } => *epoch,
            Self::Steps(steps) => steps.epoch,
            Self::Passes(passes) => passes.epoch,
        }
    }

    /// Lets the steps or the passes go, and answers how many there were.
    fn empty(&mut self) -> usize {
        match self {
            Self::Submitted { .. } | Self::Settled { .. } => 0,
            Self::Steps(steps) => std::mem::take(&mut steps.spans).len(),
            Self::Passes(passes) => {
                passes.is_complete = false;
                std::mem::take(&mut passes.passes).len()
            }
        }
    }
}

/// The journal of facts about frames, numbered from 1: those of the segments the track holds, so that
/// each segment of a long span still has what became of it. A fact stays under its number, and a
/// reader sees by the numbers that some are gone.
///
/// A frame whose tracks redraw at every tick has a set of each lane at each, with no segment between
/// them, so redraws are kept apart and bounded by themselves: past [`FACTS_KEPT`] of them, or
/// [`SPANS_KEPT`] steps and passes in all, the oldest redraw goes. What a frame was and its first
/// drawing are never given up for a redraw. Where no redraw is left, the oldest first drawings are
/// emptied and stay as facts that tell no time.
///
/// Adding a fact does work bounded by what it holds: facts of segments that are gone leave a few at a
/// time.
#[derive(Debug, Default)]
struct Facts {
    last_seq: u64,
    /// What became of the frames, and the first set of each lane. A submit comes before what else is
    /// known of its frame.
    frames: VecDeque<(u64, JournalFact)>,
    /// The later sets, none of them empty.
    redraws: VecDeque<(u64, JournalFact)>,
    /// The steps and passes of both.
    spans: usize,
    /// How many of the oldest of `frames` have none left to give.
    emptied: usize,
    /// The newest frame with a set of the raster, and of the GPU.
    drawn: [Option<FrameEpoch>; 2],
}

impl Facts {
    /// Advances sequence numbers for `count` timing sets the engine's inbox dropped before
    /// the owner drained them, so `perf.read` reports the gap in `dropped` (ADR-0603 §3).
    fn note_dropped(&mut self, count: u64) {
        self.last_seq = self.last_seq.saturating_add(count);
    }

    /// Adds `fact`, and lets some of those go that are of segments before `oldest_segment`.
    fn push(&mut self, fact: JournalFact, oldest_segment: u64) {
        self.leave(oldest_segment);
        let added = fact.spans().0;
        let is_redraw = self.is_redraw(&fact);
        if is_redraw && added == 0 {
            return;
        }
        self.last_seq = self.last_seq.saturating_add(1);
        self.spans += added;
        let to = if is_redraw {
            &mut self.redraws
        } else {
            &mut self.frames
        };
        to.push_back((self.last_seq, fact));
        if self.frames.len() > FACTS_KEPT {
            self.pop_frame();
        }
        // Each redraw holds a step at least, so no more of them go than steps came.
        while self.redraws.len() > FACTS_KEPT || self.spans > SPANS_KEPT {
            if !self.pop_redraw() {
                break;
            }
        }
        for _ in 0..added + LEAVING {
            if self.spans <= SPANS_KEPT || self.emptied + 1 >= self.frames.len() {
                break;
            }
            self.spans -= self.frames[self.emptied].1.empty();
            self.emptied += 1;
        }
    }

    /// Lets the first facts of segments before `oldest_segment` go, [`LEAVING`] of each list at most.
    fn leave(&mut self, oldest_segment: u64) {
        for _ in 0..LEAVING {
            match self.frames.front() {
                Some((_, JournalFact::Submitted { segment, .. })) if *segment >= oldest_segment => {
                    break;
                }
                None => break,
                // The first fact is of a segment that is gone, as is a frame whose submit is not
                // before it.
                Some(_) => self.pop_frame(),
            }
        }
        let Some((_, JournalFact::Submitted { epoch, .. })) = self.frames.front() else {
            return;
        };
        let oldest = *epoch;
        for _ in 0..LEAVING {
            let first = self.redraws.front();
            if first.is_none_or(|(_, redraw)| redraw.epoch() >= oldest) {
                break;
            }
            self.pop_redraw();
        }
    }

    /// Whether `fact` is a set of a frame that has one of its lane.
    fn is_redraw(&mut self, fact: &JournalFact) -> bool {
        let drawn = match fact {
            JournalFact::Submitted { .. } | JournalFact::Settled { .. } => return false,
            JournalFact::Steps(_) => &mut self.drawn[0],
            JournalFact::Passes(_) => &mut self.drawn[1],
        };
        let epoch = Some(fact.epoch());
        let is_redraw = *drawn >= epoch;
        *drawn = epoch.max(*drawn);
        is_redraw
    }

    fn pop_frame(&mut self) {
        if let Some((_, gone)) = self.frames.pop_front() {
            self.spans -= gone.spans().0;
            self.emptied = self.emptied.saturating_sub(1);
        }
    }

    /// Lets the oldest redraw go, and says whether there was one.
    fn pop_redraw(&mut self) -> bool {
        let gone = self.redraws.pop_front();
        if let Some((_, gone)) = &gone {
            self.spans -= gone.spans().0;
        }
        gone.is_some()
    }

    /// The facts after `since`, in the order of their numbers.
    fn after(&self, since: u64) -> impl Iterator<Item = &(u64, JournalFact)> {
        let after =
            |list: &VecDeque<(u64, JournalFact)>| list.partition_point(|(seq, _)| *seq <= since);
        let mut frames = self.frames.range(after(&self.frames)..).peekable();
        let mut redraws = self.redraws.range(after(&self.redraws)..).peekable();
        std::iter::from_fn(move || match (frames.peek(), redraws.peek()) {
            (Some((frame, _)), Some((redraw, _))) if redraw < frame => redraws.next(),
            (Some(_), _) => frames.next(),
            (None, _) => redraws.next(),
        })
    }
}

/// A window's time line: the track its owners write their work to, and what became of each
/// segment's frame.
#[derive(Debug)]
pub(in crate::ui_runtime) struct WindowTimeLine {
    track: Rc<WorkTrack>,
    facts: RefCell<Facts>,
    /// What a segment's own event is about.
    frame: SubjectId,
    /// The last segment that ended, which the next submit hands over.
    last_segment: Cell<Option<u64>>,
    /// When the scene of the segment that runs began to be made.
    scene_began: Cell<Option<Instant>>,
    /// When the segment that runs began.
    segment_began: Cell<Option<Instant>>,
    /// The epoch of the first frame handed over since the time line was made.
    first_epoch: Cell<Option<FrameEpoch>>,
}

impl WindowTimeLine {
    /// The time line of `presentation`'s window: the one its spans hold, or a new one its owners
    /// write to from now.
    pub(super) fn join(presentation: &PresentationState) -> Option<Rc<Self>> {
        let slot = presentation.dev_agent.borrow();
        let slot = slot.as_ref()?;
        if let Some(there) = slot.time_line.borrow().upgrade() {
            return Some(there);
        }
        let track = Rc::new(WorkTrack::new(TRACK_EVENTS));
        let frame = track.subject(SubjectKey::Phase("frame"), "frame", None);
        presentation
            .widgets()
            .with_build_owner(|owner: &BuildOwner| owner.track_work(&track));
        presentation
            .pipeline()
            .with_mut(|owner: &mut PipelineOwner| owner.track_work(&track));
        let made = Rc::new(Self {
            track,
            facts: RefCell::default(),
            frame,
            last_segment: Cell::new(None),
            scene_began: Cell::new(None),
            segment_began: Cell::new(None),
            first_epoch: Cell::new(None),
        });
        *slot.time_line.borrow_mut() = Rc::downgrade(&made);
        Some(made)
    }

    /// The time line `presentation`'s spans hold, if any does.
    pub(in crate::ui_runtime) fn of(presentation: &PresentationState) -> Option<Rc<Self>> {
        let slot = presentation.dev_agent.borrow();
        slot.as_ref()?.time_line.borrow().upgrade()
    }

    /// Writes `fact`.
    pub(in crate::ui_runtime) fn learn(&self, fact: FrameFact) {
        let kept = match fact {
            FrameFact::SegmentBegan => {
                // A segment that waits (for text to be prepared) runs again before it ends: it
                // is one segment, from its first beginning.
                if self.segment_began.get().is_none() {
                    self.segment_began.set(Some(Instant::now()));
                }
                return;
            }
            FrameFact::SceneBegan => {
                self.scene_began.set(Some(Instant::now()));
                return;
            }
            FrameFact::SceneEnded => {
                if let Some(began) = self.scene_began.take() {
                    let scene = SubjectKey::Phase("scene");
                    self.track.record(
                        work_track::WorkKind::Scene,
                        self.track.subject(scene, "scene", None),
                        began,
                        began.elapsed(),
                    );
                }
                return;
            }
            FrameFact::SegmentEnded => {
                // Timed here, on the clock the owners' events are on: a presentation's own
                // clock can be a test's, which the track knows nothing of.
                if let Some(began) = self.segment_began.take() {
                    self.track.record(
                        work_track::WorkKind::Phase,
                        self.frame,
                        began,
                        began.elapsed(),
                    );
                }
                // Left where making the scene unwound: no later scene began then.
                self.scene_began.set(None);
                let segment = self.track.end_segment(flui_foundation::heap::held());
                self.last_segment.set(Some(segment));
                return;
            }
            FrameFact::Submitted(epoch) => {
                let Some(segment) = self.last_segment.get() else {
                    return;
                };
                if self.first_epoch.get().is_none() {
                    self.first_epoch.set(Some(epoch));
                }
                JournalFact::Submitted { segment, epoch }
            }
            // A frame handed over before this time line was made has no segment here, and is counted
            // or timed while it is kept: that is no fact of this one.
            FrameFact::Settled(epoch, _) if !self.holds(epoch) => return,
            FrameFact::Settled(epoch, frame) => JournalFact::Settled { epoch, frame },
            // A sink keeps what nobody took, so the first sets it hands over can be of frames
            // from before this time line, an earlier one's among them: those have no place on
            // its axis.
            FrameFact::Timed(timing) if !self.holds(timing.epoch()) => return,
            FrameFact::Timed(FrameTiming::Steps(steps)) => JournalFact::Steps(steps),
            FrameFact::Timed(FrameTiming::Passes(passes)) => JournalFact::Passes(passes),
            FrameFact::Timed(_) => return,
            FrameFact::TimingsDropped(count) => {
                if count > 0 && self.first_epoch.get().is_some() {
                    self.facts.borrow_mut().note_dropped(count);
                }
                return;
            }
        };
        let oldest = self.track.oldest_segment();
        self.facts.borrow_mut().push(kept, oldest);
    }

    /// Whether the frame of `epoch` was handed over while this time line was kept.
    fn holds(&self, epoch: FrameEpoch) -> bool {
        self.first_epoch.get().is_some_and(|first| epoch >= first)
    }

    /// What `perf.read` answers for `params`.
    pub(super) fn read(
        &self,
        presentation: &PresentationState,
        params: &TimelineParams,
    ) -> Timeline {
        let since = params.since.unwrap_or(0);
        let max = params.max_entries.map_or(DEFAULT_ENTRIES, |max| {
            usize::try_from(max).map_or(MAX_ENTRIES, |max| max.clamp(1, MAX_ENTRIES))
        });
        let mut told = Timeline::new(clock_us(self.track.origin(), presentation));
        told.period_us = presentation.pace.interval().map(us);
        match params.journal {
            TimelineJournal::Work => self.read_work(since, max, &mut told),
            TimelineJournal::Frames => self.read_frames(since, max, &mut told),
            TimelineJournal::Subjects => self.read_subjects(since, max, &mut told),
            _ => {}
        }
        told
    }

    fn read_work(&self, since: u64, max: usize, told: &mut Timeline) {
        let read = self.track.read_work(since, max, ANSWER_BYTES / EVENT_BYTES);
        told.dropped = read.dropped;
        told.has_more = read.has_more;
        told.work = read.entries.iter().map(work_entry).collect();
    }

    fn read_frames(&self, since: u64, max: usize, told: &mut Timeline) {
        let facts = self.facts.borrow();
        let origin = self.track.origin();
        let mut bytes = 0_usize;
        let mut last = since;
        for (seq, fact) in facts.after(since) {
            let (spans, names) = fact.spans();
            bytes += ENTRY_BYTES + spans * SPAN_BYTES + names;
            let fits = bytes <= ANSWER_BYTES || told.frames.is_empty();
            if told.frames.len() == max || !fits {
                told.has_more = true;
                break;
            }
            // The numbers that are passed over are of facts that are gone.
            told.dropped += seq - last - 1;
            last = *seq;
            told.frames.push(frame_fact(*seq, fact, origin));
        }
        if !told.has_more {
            // Trailing engine-inbox drops (or evicted facts past `last`) advance `last_seq`
            // without appending an entry; report them once the reader reaches the tail.
            told.dropped += facts.last_seq.saturating_sub(last);
        }
    }

    fn read_subjects(&self, since: u64, max: usize, told: &mut Timeline) {
        let from = u32::try_from(since).unwrap_or(u32::MAX);
        let mut bytes = 0_usize;
        // Numbered from the subjects, not from a range begun at `since`: a range's next step
        // overflows at the largest `since` a caller can send.
        // One more than is told, to know whether there is one.
        let read = self.track.read_subjects(from, max.saturating_add(1));
        for (at, subject) in (1_u64..).zip(read) {
            let seq = since.saturating_add(at);
            let created_at = subject.created_at.map(ToString::to_string);
            bytes += ENTRY_BYTES + subject.name.len() + created_at.as_ref().map_or(0, String::len);
            let fits = bytes <= ANSWER_BYTES || told.subjects.is_empty();
            if told.subjects.len() == max || !fits {
                told.has_more = true;
                break;
            }
            told.subjects
                .push(WorkSubject::new(seq, subject.name, created_at));
        }
    }
}

/// `kind` on the wire.
fn work_kind(kind: work_track::WorkKind) -> WorkKind {
    match kind {
        work_track::WorkKind::Build => WorkKind::Build,
        work_track::WorkKind::Layout => WorkKind::Layout,
        work_track::WorkKind::Paint => WorkKind::Paint,
        work_track::WorkKind::Semantics => WorkKind::Semantics,
        work_track::WorkKind::Scene => WorkKind::Scene,
        work_track::WorkKind::Phase => WorkKind::Phase,
        _ => WorkKind::Unknown,
    }
}

fn work_entry(entry: &work_track::WorkEntry) -> WorkEntry {
    let mut told = WorkEntry::new(entry.seq, entry.segment, entry.is_last);
    told.lost = entry.lost;
    told.heap_bytes = entry.heap_bytes;
    for event in &entry.events {
        told.push(
            event.began_us(),
            f64::from(event.spent_100ns()) / 10.0,
            work_kind(event.kind()),
            event.depth(),
            u64::from(event.subject().index()) + 1,
        );
    }
    told
}

fn frame_fact(seq: u64, fact: &JournalFact, origin: Instant) -> ToldFact {
    let since_origin = |at: Instant| us(at.saturating_duration_since(origin));
    match fact {
        JournalFact::Submitted { segment, epoch } => {
            let mut told = ToldFact::new(seq, FrameFactKind::Submitted, epoch.get());
            told.segment = Some(*segment);
            told
        }
        JournalFact::Settled { epoch, frame } => {
            let mut told = ToldFact::new(seq, FrameFactKind::Settled, epoch.get());
            told.frame = Some(*frame);
            told
        }
        JournalFact::Steps(steps) => {
            let mut told = ToldFact::new(seq, FrameFactKind::Steps, steps.epoch.get());
            told.spans = steps
                .spans
                .iter()
                .map(|span| {
                    TimedSpan::new(span.step.name(), since_origin(span.began), us(span.spent))
                })
                .collect();
            told
        }
        JournalFact::Passes(passes) => {
            // A pass is placed from the hand-over of its frame: the GPU's clock has no instant
            // of the app's, and its first pass begins no earlier than that.
            let handed = passes.submitted_at.saturating_duration_since(origin);
            let at = |since_first: Duration| us(handed.saturating_add(since_first));
            let mut told = ToldFact::new(seq, FrameFactKind::Passes, passes.epoch.get());
            told.spans = passes
                .passes
                .iter()
                .map(|pass| {
                    TimedSpan::new(
                        pass.label,
                        at(pass.begin),
                        us(pass.end.saturating_sub(pass.begin)),
                    )
                })
                .collect();
            told.complete = Some(passes.is_complete);
            told
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time_line() -> WindowTimeLine {
        let track = Rc::new(WorkTrack::new(TRACK_EVENTS));
        let frame = track.subject(SubjectKey::Phase("frame"), "frame", None);
        WindowTimeLine {
            track,
            facts: RefCell::default(),
            frame,
            last_segment: Cell::new(None),
            scene_began: Cell::new(None),
            segment_began: Cell::new(None),
            first_epoch: Cell::new(None),
        }
    }

    /// A segment of more events than an answer holds is read as several answers, each of whole
    /// entries and under half of the protocol's longest line with every number at its longest,
    /// and the parts hold every event once.
    #[test]
    fn a_segment_longer_than_an_answer_is_read_in_parts() {
        let time_line = time_line();
        let written = 3 * work_track::ENTRY_EVENTS + 100;
        // Three hours in, with events of a tenth of a second: longer numbers than a frame writes.
        let began = time_line.track.origin() + Duration::from_hours(3);
        for _ in 0..written - 1 {
            time_line.track.record(
                work_track::WorkKind::Semantics,
                time_line.frame,
                began,
                Duration::from_millis(123),
            );
        }
        time_line.segment_began.set(Some(began));
        time_line.learn(FrameFact::SegmentEnded);

        let mut since = 0;
        let mut read = 0;
        let mut answers = 0;
        loop {
            let mut told = Timeline::new(u64::MAX);
            time_line.read_work(since, MAX_ENTRIES, &mut told);
            let Some(last) = told.work.last() else { break };
            answers += 1;
            assert_eq!(told.dropped, 0);
            let line = serde_json::to_string(&told).expect("an answer is JSON");
            assert!(
                line.len() <= ANSWER_BYTES,
                "an answer of {} bytes is past half a line",
                line.len()
            );
            for entry in &told.work {
                assert_eq!(entry.segment, 1);
                assert!(entry.kind.len() <= work_track::ENTRY_EVENTS);
                read += entry.kind.len();
            }
            since = last.seq;
            assert_eq!(told.has_more, !last.last, "the segment is all there is");
            if last.last {
                assert_eq!(*last.kind.last().expect("an event"), WorkKind::Phase);
            }
        }
        assert_eq!(read, written);
        assert!(answers >= 3, "{answers} answers held {written} events");
    }

    /// A segment that began twice before it ended (it waited for text to be prepared) is one
    /// segment, and its own event holds what its first run wrote.
    #[test]
    fn a_segment_that_waited_is_one_from_its_first_beginning() {
        let time_line = time_line();
        time_line.learn(FrameFact::SegmentBegan);
        drop(
            time_line
                .track
                .open(work_track::WorkKind::Build, time_line.frame),
        );
        time_line.learn(FrameFact::SegmentBegan);
        drop(
            time_line
                .track
                .open(work_track::WorkKind::Layout, time_line.frame),
        );
        time_line.learn(FrameFact::SegmentEnded);

        let mut told = Timeline::new(0);
        time_line.read_work(0, MAX_ENTRIES, &mut told);
        assert_eq!(told.work.len(), 1);
        let entry = &told.work[0];
        assert_eq!(
            entry.kind,
            [WorkKind::Build, WorkKind::Layout, WorkKind::Phase]
        );
        assert!(
            entry.began_us[2] <= entry.began_us[0],
            "the segment began before its first event: {entry:?}"
        );
    }

    /// An answer says whether it left entries out, of each journal, so that a client asks once where one
    /// answer held them all.
    #[test]
    fn an_answer_says_whether_it_left_entries_out() {
        let time_line = time_line();
        for epoch in 0..3 {
            time_line.learn(FrameFact::SegmentBegan);
            time_line.learn(FrameFact::SegmentEnded);
            time_line.learn(FrameFact::Submitted(FrameEpoch::from_raw(epoch)));
        }
        for name in ["one", "two"] {
            let key = work_track::SubjectKey::Phase(name);
            time_line.track.subject(key, name, None);
        }
        let subjects = time_line.track.read_subjects(0, usize::MAX).len();
        type Read = fn(&WindowTimeLine, u64, usize, &mut Timeline);
        let journals: [(Read, usize); 3] = [
            (WindowTimeLine::read_work, 3),
            (WindowTimeLine::read_frames, 3),
            (WindowTimeLine::read_subjects, subjects),
        ];
        for (nth, (read, held)) in journals.into_iter().enumerate() {
            for (max, has_more) in [(held - 1, true), (held, false), (MAX_ENTRIES, false)] {
                let mut told = Timeline::new(0);
                read(&time_line, 0, max, &mut told);
                let entries = told.work.len() + told.frames.len() + told.subjects.len();
                assert_eq!(entries, max.min(held), "journal {nth}");
                assert_eq!(told.has_more, has_more, "journal {nth}, at most {max}");
            }
        }
    }

    /// `since` is a number a caller sends: the largest one answers nothing, of each journal.
    #[test]
    fn a_read_from_past_every_number_answers_nothing() {
        let time_line = time_line();
        time_line.learn(FrameFact::SegmentBegan);
        time_line.learn(FrameFact::SegmentEnded);
        time_line.learn(FrameFact::Submitted(FrameEpoch::ZERO));
        for since in [u64::MAX, u64::MAX - 1, u64::from(u32::MAX)] {
            let mut told = Timeline::new(0);
            time_line.read_work(since, MAX_ENTRIES, &mut told);
            time_line.read_frames(since, MAX_ENTRIES, &mut told);
            time_line.read_subjects(since, MAX_ENTRIES, &mut told);
            assert_eq!(
                (told.work.len(), told.frames.len(), told.subjects.len()),
                (0, 0, 0),
                "{since}"
            );
            assert_eq!(told.dropped, 0);
        }
    }

    /// A sink hands over what it kept of frames from before the time line, an earlier time
    /// line's last frames among them: they are no facts of this one.
    #[test]
    fn timings_of_frames_from_before_the_time_line_are_left_out() {
        let time_line = time_line();
        let (before, first) = (FrameEpoch::from_raw(7), FrameEpoch::from_raw(8));
        let steps =
            |epoch| FrameFact::Timed(FrameTiming::Steps(RasterSteps::new(epoch, Vec::new())));
        time_line.learn(steps(before));
        time_line.learn(FrameFact::SegmentBegan);
        time_line.learn(FrameFact::SegmentEnded);
        time_line.learn(FrameFact::Submitted(first));
        time_line.learn(steps(before));
        time_line.learn(steps(first));
        time_line.learn(steps(first.next()));

        let mut told = Timeline::new(0);
        time_line.read_frames(0, MAX_ENTRIES, &mut told);
        let read: Vec<(FrameFactKind, u64)> = told
            .frames
            .iter()
            .map(|fact| (fact.kind, fact.epoch))
            .collect();
        assert_eq!(
            read,
            [
                (FrameFactKind::Submitted, 8),
                (FrameFactKind::Steps, 8),
                (FrameFactKind::Steps, 9)
            ]
        );
    }

    /// Every fact the journal of frames holds.
    fn every_fact(time_line: &WindowTimeLine) -> Timeline {
        let mut every = Timeline::new(0);
        let mut since = 0;
        loop {
            let mut told = Timeline::new(0);
            time_line.read_frames(since, MAX_ENTRIES, &mut told);
            every.dropped += told.dropped;
            let Some(last) = told.frames.last() else {
                return every;
            };
            since = last.seq;
            every.frames.append(&mut told.frames);
        }
    }

    /// A long span of small frames, and one whose track took the oldest back: each segment the track
    /// holds has its submit still, and the facts of the others went with them.
    #[test]
    fn a_segment_the_track_holds_has_the_facts_of_its_frame() {
        for (segments, events) in [(6000, 1), (6000, 100)] {
            let time_line = time_line();
            for nth in 1..=segments {
                let epoch = FrameEpoch::from_raw(nth);
                for _ in 1..events {
                    drop(
                        time_line
                            .track
                            .open(work_track::WorkKind::Build, time_line.frame),
                    );
                }
                time_line.learn(FrameFact::SegmentBegan);
                time_line.learn(FrameFact::SegmentEnded);
                time_line.learn(FrameFact::Submitted(epoch));
                time_line.learn(FrameFact::Settled(epoch, nth));
                time_line.learn(FrameFact::Timed(FrameTiming::Steps(RasterSteps::new(
                    epoch,
                    Vec::new(),
                ))));
            }
            let oldest = time_line.track.oldest_segment();
            assert_eq!(oldest > 1, events > 1, "{oldest}");
            let told = every_fact(&time_line);
            let submitted: Vec<u64> = told.frames.iter().filter_map(|fact| fact.segment).collect();
            assert_eq!(submitted, (oldest..=segments).collect::<Vec<_>>());
            assert_eq!(told.dropped, 3 * (oldest - 1));
        }
    }

    fn steps(epoch: FrameEpoch, count: usize) -> FrameFact {
        let span = flui_foundation::StepSpan::new(
            flui_foundation::RasterStep::Record,
            Instant::now(),
            Duration::from_micros(1),
        );
        FrameFact::Timed(FrameTiming::Steps(RasterSteps::new(
            epoch,
            vec![span; count],
        )))
    }

    /// One segment whose frame is handed over under `epoch`.
    fn hand_over(time_line: &WindowTimeLine, epoch: FrameEpoch) {
        time_line.learn(FrameFact::SegmentBegan);
        time_line.learn(FrameFact::SegmentEnded);
        time_line.learn(FrameFact::Submitted(epoch));
    }

    /// The facts that are kept, and the steps they hold.
    fn kept(time_line: &WindowTimeLine) -> (usize, usize) {
        let facts = time_line.facts.borrow();
        let every = || facts.frames.iter().chain(&facts.redraws);
        let spans = every().map(|(_, fact)| fact.spans().0).sum();
        assert_eq!(facts.spans, spans);
        (every().count(), spans)
    }

    /// A frame whose tracks redraw at every tick has set upon set: the oldest redraws go, under their
    /// numbers, and what became of the frame stays with its first drawing.
    #[test]
    fn the_sets_of_a_frame_redrawn_for_long_are_bounded() {
        let first = FrameEpoch::from_raw(1);
        for (spans, dropped) in [(1, 4), (1000, 5)] {
            let time_line = time_line();
            hand_over(&time_line, first);
            let sets = SPANS_KEPT / spans + dropped as usize;
            for _ in 0..sets {
                time_line.learn(steps(first, spans));
            }
            assert_eq!(kept(&time_line).1, SPANS_KEPT / spans * spans);
            let mut told = Timeline::new(0);
            time_line.read_frames(0, 4, &mut told);
            assert_eq!((told.dropped, told.frames[0].segment), (dropped, Some(1)));
            assert_eq!(told.frames[1].spans.len(), spans, "its first drawing");
            let numbers: Vec<u64> = told.frames.iter().map(|fact| fact.seq).collect();
            assert_eq!(numbers, [1, 2, dropped + 3, dropped + 4]);

            // The next frame costs what one does.
            let before = kept(&time_line).0;
            hand_over(&time_line, first.next());
            assert_eq!(kept(&time_line).0, before + 1);

            let mut told = Timeline::new(0);
            let last = sets as u64 + 2;
            time_line.read_frames(last - 1, 4, &mut told);
            assert_eq!((told.dropped, told.frames[0].seq), (0, last));
            time_line.read_frames(last + 5, 4, &mut told);
            assert_eq!((told.dropped, told.frames.len()), (0, 1));
        }
    }

    /// Where no frame was redrawn, the oldest first drawings lose their steps, and stay as facts.
    #[test]
    fn the_oldest_drawings_are_emptied_past_the_bound() {
        let time_line = time_line();
        for nth in 1..=SPANS_KEPT as u64 / 1000 + 5 {
            hand_over(&time_line, FrameEpoch::from_raw(nth));
            time_line.learn(steps(FrameEpoch::from_raw(nth), 1000));
        }
        assert_eq!(kept(&time_line).1, SPANS_KEPT / 1000 * 1000);
        let told = every_fact(&time_line);
        assert_eq!(told.dropped, 0);
        let drawn = told.frames.iter().filter(|fact| fact.segment.is_none());
        let emptied = drawn.take_while(|fact| fact.spans.is_empty());
        assert_eq!(emptied.count(), 5);
    }

    /// The facts of segments that are gone leave a few at a time, one long redrawn or many at once: no
    /// frame pays for all of them.
    #[test]
    fn the_facts_of_gone_segments_leave_a_few_at_a_time() {
        for (segments, sets) in [(1, 1000), (500, 1)] {
            let time_line = time_line();
            for nth in 1..=segments {
                hand_over(&time_line, FrameEpoch::from_raw(nth));
                for _ in 0..sets {
                    time_line.learn(steps(FrameEpoch::from_raw(nth), 1));
                }
            }
            for _ in 0..TRACK_EVENTS {
                drop(
                    time_line
                        .track
                        .open(work_track::WorkKind::Build, time_line.frame),
                );
            }
            let mut before = kept(&time_line).0;
            for nth in segments + 1..segments + 200 {
                hand_over(&time_line, FrameEpoch::from_raw(nth));
                let now = kept(&time_line).0;
                assert!(before <= now + 2 * LEAVING, "{before} facts, then {now}");
                before = now;
            }
            let told = every_fact(&time_line);
            assert!(
                told.frames.iter().all(|fact| fact.epoch > segments),
                "the facts of the segments that are gone are gone"
            );
        }
    }

    /// A frame in flight as the time line is made is counted while it is kept: it is no fact of it, and
    /// holds back none of those that leave with their segments.
    #[test]
    fn a_frame_handed_over_before_the_time_line_is_not_counted_on_it() {
        let time_line = time_line();
        let before = FrameEpoch::from_raw(7);
        time_line.learn(FrameFact::Settled(before, 1));
        hand_over(&time_line, before.next());
        time_line.learn(FrameFact::Settled(before, 1));
        time_line.learn(FrameFact::Settled(before.next(), 2));
        let told = every_fact(&time_line);
        let frames: Vec<_> = told
            .frames
            .iter()
            .map(|fact| (fact.seq, fact.frame))
            .collect();
        assert_eq!((told.dropped, frames), (0, vec![(1, None), (2, Some(2))]));
    }
}
