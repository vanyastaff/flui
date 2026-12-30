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

/// The facts about frames a time line keeps; the oldest gives way.
const FACTS_KEPT: usize = 4096;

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
}

/// A fact as the journal keeps it.
#[derive(Debug)]
enum Kept {
    Submitted { segment: u64, epoch: FrameEpoch },
    Settled { epoch: FrameEpoch, frame: u64 },
    Steps(RasterSteps),
    Passes(GpuPassTimes),
}

impl Kept {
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
}

/// The journal of facts about frames: the last [`FACTS_KEPT`], numbered from 1.
#[derive(Debug, Default)]
struct Facts {
    last_seq: u64,
    kept: VecDeque<Kept>,
}

impl Facts {
    fn push(&mut self, fact: Kept) -> Option<Kept> {
        self.last_seq = self.last_seq.saturating_add(1);
        let gone = (self.kept.len() == FACTS_KEPT)
            .then(|| self.kept.pop_front())
            .flatten();
        self.kept.push_back(fact);
        gone
    }

    /// The number of the oldest fact kept, or of the next one where none is.
    fn first_seq(&self) -> u64 {
        let kept = u64::try_from(self.kept.len()).unwrap_or(u64::MAX);
        self.last_seq.saturating_sub(kept).saturating_add(1)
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

    /// Writes `fact`. What a fact that gave way held is dropped after the journal is let go.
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
                Kept::Submitted { segment, epoch }
            }
            FrameFact::Settled(epoch, frame) => Kept::Settled { epoch, frame },
            // A sink keeps what nobody took, so the first sets it hands over can be of frames
            // from before this time line, an earlier one's among them: those have no place on
            // its axis.
            FrameFact::Timed(timing) if !self.holds(timing.epoch()) => return,
            FrameFact::Timed(FrameTiming::Steps(steps)) => Kept::Steps(steps),
            FrameFact::Timed(FrameTiming::Passes(passes)) => Kept::Passes(passes),
            FrameFact::Timed(_) => return,
        };
        let gone = self.facts.borrow_mut().push(kept);
        drop(gone);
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
        told.work = read.entries.iter().map(work_entry).collect();
    }

    fn read_frames(&self, since: u64, max: usize, told: &mut Timeline) {
        let facts = self.facts.borrow();
        let first = facts.first_seq();
        told.dropped = first.saturating_sub(since.saturating_add(1));
        let skipped =
            usize::try_from(since.saturating_add(1).saturating_sub(first)).unwrap_or(usize::MAX);
        let origin = self.track.origin();
        let mut bytes = 0_usize;
        for (seq, fact) in (first..).zip(&facts.kept).skip(skipped).take(max) {
            let (spans, names) = fact.spans();
            bytes += ENTRY_BYTES + spans * SPAN_BYTES + names;
            if bytes > ANSWER_BYTES && !told.frames.is_empty() {
                break;
            }
            told.frames.push(frame_fact(seq, fact, origin));
        }
    }

    fn read_subjects(&self, since: u64, max: usize, told: &mut Timeline) {
        let from = u32::try_from(since).unwrap_or(u32::MAX);
        let mut bytes = 0_usize;
        // Numbered from the subjects, not from a range begun at `since`: a range's next step
        // overflows at the largest `since` a caller can send.
        for (at, subject) in (1_u64..).zip(self.track.read_subjects(from, max)) {
            let seq = since.saturating_add(at);
            let created_at = subject.created_at.map(ToString::to_string);
            bytes += ENTRY_BYTES + subject.name.len() + created_at.as_ref().map_or(0, String::len);
            if bytes > ANSWER_BYTES && !told.subjects.is_empty() {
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

fn frame_fact(seq: u64, fact: &Kept, origin: Instant) -> ToldFact {
    let since_origin = |at: Instant| us(at.saturating_duration_since(origin));
    match fact {
        Kept::Submitted { segment, epoch } => {
            let mut told = ToldFact::new(seq, FrameFactKind::Submitted, epoch.get());
            told.segment = Some(*segment);
            told
        }
        Kept::Settled { epoch, frame } => {
            let mut told = ToldFact::new(seq, FrameFactKind::Settled, epoch.get());
            told.frame = Some(*frame);
            told
        }
        Kept::Steps(steps) => {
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
        Kept::Passes(passes) => {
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

    /// The journal of frames keeps its last facts under the numbers they were written with, and a
    /// read from before them says how many gave way.
    #[test]
    fn the_journal_of_frames_keeps_its_last_facts() {
        let time_line = time_line();
        let written = FACTS_KEPT as u64 + 3;
        for frame in 1..=written {
            time_line.learn(FrameFact::Settled(FrameEpoch::ZERO, frame));
        }
        let mut told = Timeline::new(0);
        time_line.read_frames(0, MAX_ENTRIES, &mut told);
        assert_eq!(told.dropped, 3);
        assert_eq!(told.frames.len(), MAX_ENTRIES);
        assert_eq!((told.frames[0].seq, told.frames[0].frame), (4, Some(4)));

        let mut told = Timeline::new(0);
        time_line.read_frames(written - 2, MAX_ENTRIES, &mut told);
        assert_eq!(told.dropped, 0);
        let read: Vec<u64> = told.frames.iter().map(|fact| fact.seq).collect();
        assert_eq!(read, [written - 1, written]);

        let mut told = Timeline::new(0);
        time_line.read_frames(written + 5, MAX_ENTRIES, &mut told);
        assert_eq!((told.dropped, told.frames.len()), (0, 0));
    }
}
