//! The last frames of the window that is followed, each with what it took and what led to it, as
//! the app tells them unasked.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use flui_driver::protocol::act::JournalSpan;
use flui_driver::protocol::events::{Event, FrameEvent, FrameRaster, FrameWork};
use flui_driver::protocol::input::JournalEntry;
use flui_driver::protocol::input_recording::{Disposition, Row};
use flui_driver::protocol::record::{RecordEvent, Recording, RecordingNumber};
use flui_driver::protocol::trail::TrailSpan;

use crate::tree::Stage;

/// How many of the last frames are kept.
pub(crate) const KEPT: usize = 300;

/// How many inputs are kept for one frame, and how many turns of its gestures: the last of them.
/// A mouse that moves over a window that has nothing to draw gives any number of them.
const CAUSES: usize = 64;

/// One frame of the app.
#[derive(Debug, Clone)]
pub(crate) struct Frame {
    /// Its number in its window.
    pub(crate) number: u64,
    /// Whether it reached the screen.
    pub(crate) presented: bool,
    /// What it took; `None` where all that was told of it is that it was lost.
    pub(crate) work: Option<FrameWork>,
    /// What its raster took, where the app's backend counts it.
    pub(crate) raster: Option<FrameRaster>,
    /// What it took on the GPU, once a later frame told it; `None` until then, and for good where
    /// the device times no frames.
    pub(crate) gpu_us: Option<u64>,
    /// The bytes of Rust heap the app held after it, in a build that counts them.
    pub(crate) heap_bytes: Option<u64>,
    /// The inputs that were delivered since the last frame that reached the screen.
    pub(crate) inputs: Vec<JournalEntry>,
    /// How many came before `inputs` and are not kept.
    pub(crate) earlier_inputs: u64,
    /// What came of the gestures in that time.
    pub(crate) gestures: Vec<GestureTurn>,
    /// The app's trail of that time.
    pub(crate) trail: Option<TrailSpan>,
    /// How many events the app dropped before this one: frames may be missing before it, and
    /// causes of its own.
    pub(crate) missed: u64,
}

impl Frame {
    /// Whether it took longer than the display shows a frame: its build, layout and paint did, or
    /// its raster did by itself.
    pub(crate) fn is_late(&self) -> bool {
        self.work.and_then(|work| work.is_late()) == Some(true) || self.is_late_in_raster()
    }

    /// Whether its raster alone took longer than the display shows a frame. The raster may run
    /// beside the next frame's build, so no sum with the frame's own work is judged.
    pub(crate) fn is_late_in_raster(&self) -> bool {
        let period = self.work.and_then(|work| work.period_us);
        match (self.raster, period) {
            (Some(raster), Some(period)) => raster_work_us(raster) > period,
            _ => false,
        }
    }

    /// When it was painted, on the clock the gestures are told on.
    fn painted_us(&self) -> Option<u64> {
        let work = self.work?;
        Some(work.began_us.saturating_add(work.took_us))
    }

    /// Whether an input led to it.
    pub(crate) fn has_input(&self) -> bool {
        !self.inputs.is_empty() || self.earlier_inputs > 0
    }
}

/// What `raster` worked: the whole of it without its present, which waits for the display where
/// the backend's present blocks.
pub(crate) fn raster_work_us(raster: FrameRaster) -> u64 {
    raster
        .took_us
        .saturating_sub(raster.steps.present_us.unwrap_or(0))
}

/// What came of one of the gestures that a pointer could have been.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GestureTurn {
    /// The type of its recognizer.
    pub(crate) recognizer: String,
    pub(crate) turn: Turn,
    /// When, in microseconds of the clock the frames are told on.
    time_us: u64,
}

/// What happened to a gesture among those that compete for a pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// The pointer is its own.
    Won,
    /// The pointer is not its own.
    Lost,
    /// The time it waited for came, as a long press waits.
    TimeCame,
}

/// The last frames of one window, and what was told of the next one so far.
#[derive(Debug, Clone, Default)]
pub(crate) struct Timeline {
    /// The window; `None` before one is followed.
    stage: Option<Stage>,
    recording: GestureRecording,
    /// The oldest first.
    frames: VecDeque<Arc<Frame>>,
    /// The last ones that were told, whichever frames they led to: a frame that reached the screen
    /// may turn out to have been lost, and its causes to be the next one's.
    inputs: VecDeque<JournalEntry>,
    gestures: VecDeque<GestureTurn>,
    /// How many events the app dropped since the last frame.
    missed: u64,
}

/// Where the turns of the gestures come from.
#[derive(Debug, Clone, Default)]
enum GestureRecording {
    /// The app has not answered yet.
    #[default]
    Awaited,
    /// The recording that tells them, and the number its rows have for the window.
    Runs(RecordingNumber, Option<u64>),
    /// Why the app records none.
    Refused(Arc<str>),
}

impl Timeline {
    /// The timeline of the window of `stage`, which has told nothing yet.
    pub(crate) fn of(stage: Stage) -> Self {
        Self {
            stage: Some(stage),
            ..Self::default()
        }
    }

    /// The gestures are told by `recording`, or `Err` says why not.
    pub(crate) fn record_gestures(&mut self, recording: Result<&Recording, Arc<str>>) {
        self.recording = match recording {
            Ok(recording) => GestureRecording::Runs(recording.recording, recording.recorded_as),
            Err(why) => GestureRecording::Refused(why),
        };
    }

    /// Takes in what the app told, and answers whether the frames changed. What another window
    /// told, as the one followed before may still do, is none of its own.
    pub(crate) fn hear(&mut self, event: &Event) -> bool {
        let Some(Stage { window, .. }) = self.stage else {
            return false;
        };
        match event {
            Event::WindowFrame(told) if told.window == window => {
                return self.add_frame(told);
            }
            Event::InputEntryAdded(told) if told.window == window => {
                keep_last(&mut self.inputs, told.entry.clone());
            }
            Event::RecordingRow(told) if told.window == window => {
                if let Some(turn) = self.turn_of(told) {
                    let is_told = self.tell_painted(&turn);
                    keep_last(&mut self.gestures, turn);
                    return is_told;
                }
            }
            Event::EventsGap(gap) => self.missed = self.missed.saturating_add(gap.missed),
            _ => {}
        }
        false
    }

    /// The gesture's turn that `told` is, in this window.
    fn turn_of(&self, told: &RecordEvent) -> Option<GestureTurn> {
        let GestureRecording::Runs(recording, recorded_as) = self.recording else {
            return None;
        };
        let (window, t, recognizer, turn) = match &told.row {
            Row::Decision(row) => {
                let turn = match row.disposition {
                    Disposition::Accepted => Turn::Won,
                    Disposition::Rejected => Turn::Lost,
                };
                (row.window, row.t, &row.member_type, turn)
            }
            Row::Deadline(row) => (row.window, row.t, &row.member_type, Turn::TimeCame),
            _ => return None,
        };
        (told.recording == recording && Some(window) == recorded_as).then(|| GestureTurn {
            recognizer: recognizer.clone(),
            turn,
            time_us: t / 1_000,
        })
    }

    /// Adds `turn` to the frames that were painted after it and are told already, and answers
    /// whether there are any: an app whose window shows a frame at once tells what came of the
    /// gestures as the frame began after the frame itself.
    fn tell_painted(&mut self, turn: &GestureTurn) -> bool {
        let is_after = |frame: &Arc<Frame>| frame.painted_us() >= Some(turn.time_us);
        let first =
            self.frames.len() - self.frames.iter().rev().take_while(|f| is_after(f)).count();
        let mut is_told = false;
        // Every frame up to the first one that reached the screen, which has shown it.
        for frame in self.frames.range_mut(first..) {
            Arc::make_mut(frame).gestures.push(turn.clone());
            is_told = true;
            if frame.presented {
                break;
            }
        }
        is_told
    }

    /// Adds the frame `told`, and answers whether that changed the frames.
    fn add_frame(&mut self, told: &FrameEvent) -> bool {
        // The GPU answers after a frame was told: the time an event brings is an earlier frame's.
        let is_timed = told.gpu.is_some_and(|gpu| {
            let place = self
                .frames
                .partition_point(|frame| frame.number < gpu.frame);
            let timed = self.frames.get_mut(place);
            let timed = timed.filter(|frame| frame.number == gpu.frame);
            timed.is_some_and(|frame| {
                Arc::make_mut(frame).gpu_us = Some(gpu.took_us);
                true
            })
        });
        self.add_told_frame(told) || is_timed
    }

    /// Adds the frame `told` without what it says of an earlier one.
    fn add_told_frame(&mut self, told: &FrameEvent) -> bool {
        // One that turned out to have been lost is told a second time, and nothing new of it.
        let place = self
            .frames
            .partition_point(|frame| frame.number < told.frame);
        if let Some(later) = self.frames.get_mut(place) {
            // One that is gone by, or came before the first of them, has no place among them.
            let is_known = later.number == told.frame;
            if is_known {
                Arc::make_mut(later).presented = told.presented;
            }
            return is_known;
        }
        let inputs: Vec<JournalEntry> = told.inputs.map_or_default(|span| {
            let within = |entry: &&JournalEntry| (span.from..=span.to).contains(&entry.seq);
            self.inputs.iter().filter(within).cloned().collect()
        });
        let shown_us = self.frames.iter().rev().find(|frame| frame.presented);
        let shown_us = shown_us.and_then(|frame| frame.painted_us());
        let mut frame = Frame {
            number: told.frame,
            presented: told.presented,
            work: told.work,
            raster: told.raster,
            gpu_us: None,
            heap_bytes: told.heap_bytes,
            earlier_inputs: told
                .inputs
                .map_or(0, length)
                .saturating_sub(inputs.len() as u64),
            gestures: Vec::new(),
            inputs,
            trail: told.trail,
            missed: std::mem::take(&mut self.missed),
        };
        // One that came while the frame waited for its turn to be shown is the next one's.
        let painted_us = frame.painted_us();
        let is_in_it = |turn: &&GestureTurn| {
            let at = Some(turn.time_us);
            at > shown_us && at <= painted_us
        };
        frame.gestures = self.gestures.iter().filter(is_in_it).cloned().collect();
        if self.frames.len() == KEPT {
            self.frames.pop_front();
        }
        self.frames.push_back(Arc::new(frame));
        true
    }

    /// The frames as they are now; `None` before a window is followed.
    pub(crate) fn strip(&self) -> Option<Strip> {
        Some(Strip {
            stage: self.stage?,
            frames: self.frames.iter().cloned().collect(),
            no_gestures: match &self.recording {
                GestureRecording::Refused(why) => Some(Arc::clone(why)),
                GestureRecording::Awaited | GestureRecording::Runs(..) => None,
            },
        })
    }
}

/// How many entries `span` has.
const fn length(span: JournalSpan) -> u64 {
    span.to.saturating_sub(span.from).saturating_add(1)
}

/// Puts `new` last in `causes`, in the place of the first where there is no room.
fn keep_last<T>(causes: &mut VecDeque<T>, new: T) {
    if causes.len() == CAUSES {
        causes.pop_front();
    }
    causes.push_back(new);
}

/// The last frames of a window at one moment.
#[derive(Debug, Clone)]
pub(crate) struct Strip {
    /// The window.
    pub(crate) stage: Stage,
    /// The oldest first.
    pub(crate) frames: Rc<[Arc<Frame>]>,
    /// Why no frame says what came of its gestures.
    pub(crate) no_gestures: Option<Arc<str>>,
}

impl PartialEq for Strip {
    fn eq(&self, other: &Self) -> bool {
        self.stage == other.stage && Rc::ptr_eq(&self.frames, &other.frames)
    }
}

impl Strip {
    /// How long the display shows a frame, as the last frame that knows it says.
    pub(crate) fn period_us(&self) -> Option<u64> {
        let mut last = self.frames.iter().rev();
        last.find_map(|frame| frame.work?.period_us)
    }

    /// The place of the frame `number`, or of the last one before it.
    pub(crate) fn place_of(&self, number: u64) -> Option<usize> {
        self.frames
            .partition_point(|frame| frame.number <= number)
            .checked_sub(1)
    }

    /// The chosen frame as the app has told it by now: a frame may turn out to have been lost, and
    /// what came of its gestures is told after it.
    pub(crate) fn told_of(&self, chosen: &ChosenFrame) -> Option<&Arc<Frame>> {
        let place = self.place_of(chosen.frame.number)?;
        let frame = self.frames.get(place)?;
        (self.stage == chosen.stage && frame.number == chosen.frame.number).then_some(frame)
    }

    /// The frame at `place`, as a person chooses it.
    pub(crate) fn choose(&self, place: usize) -> Option<ChosenFrame> {
        Some(ChosenFrame {
            stage: self.stage,
            frame: Arc::clone(self.frames.get(place)?),
        })
    }
}

/// A frame a person chose, which stays theirs when the app has shown so many that it is kept no
/// longer.
#[derive(Debug, Clone)]
pub(crate) struct ChosenFrame {
    pub(crate) stage: Stage,
    pub(crate) frame: Arc<Frame>,
}

impl PartialEq for ChosenFrame {
    fn eq(&self, other: &Self) -> bool {
        self.stage == other.stage && self.frame.number == other.frame.number
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flui_driver::protocol::events::{FrameGpuTime, GapEvent, InputEvent};
    use flui_driver::protocol::input::{DeviceClass, InputKind};
    use flui_driver::protocol::input_recording::Deadline;
    use flui_driver::protocol::session::Epoch;
    use flui_driver::protocol::tree::WindowId;

    use super::*;

    /// The number the recording's rows have for the window.
    const RECORDED_AS: u64 = 7;

    /// The app of a test, which tells of one window.
    struct App {
        window: WindowId,
        recording: RecordingNumber,
        timeline: Timeline,
    }

    impl App {
        fn new() -> Self {
            let window = WindowId::from_u64(1 << 32).expect("a window");
            let recording = RecordingNumber::new(NonZeroU32::MIN);
            let run = Epoch::try_new(|| Ok::<_, ()>(1)).expect("a run");
            let mut timeline = Timeline::of(Stage {
                run: Some(run),
                window,
            });
            timeline.recording = GestureRecording::Runs(recording, Some(RECORDED_AS));
            Self {
                window,
                recording,
                timeline,
            }
        }

        /// Tells frame `number`, which took 1 ms from `began_us` and holds the inputs of `span`.
        fn tells_frame(&mut self, number: u64, began_us: u64, span: Option<(u64, u64)>) {
            let mut frame = FrameEvent::new(self.window, number, true);
            frame.work = Some(FrameWork::new(began_us, 1_000));
            frame.inputs = span.map(|(from, to)| JournalSpan { from, to });
            assert!(self.timeline.hear(&Event::WindowFrame(Box::new(frame))));
        }

        /// Tells that frame `number` was lost.
        fn loses(&mut self, number: u64) {
            let lost = FrameEvent::new(self.window, number, false);
            assert!(self.timeline.hear(&Event::WindowFrame(Box::new(lost))));
        }

        fn tells_input(&mut self, seq: u64) {
            let entry = JournalEntry::new(seq, DeviceClass::Mouse, InputKind::PointerDown, 0);
            let told = InputEvent::new(self.window, entry);
            assert!(!self.timeline.hear(&Event::InputEntryAdded(told)));
        }

        /// Tells that a long press had waited long enough at `at_us`, and answers whether the
        /// frames changed.
        fn tells_time_came(&mut self, at_us: u64) -> bool {
            let row = Row::Deadline(Deadline {
                window: RECORDED_AS,
                pointer: Some(1),
                sequence: None,
                t: at_us * 1_000,
                member: 1,
                member_type: "LongPress".to_owned(),
            });
            let told = RecordEvent::new(self.recording, self.window, row);
            self.timeline.hear(&Event::RecordingRow(Box::new(told)))
        }

        /// The last frame, how many inputs and gestures led to it, and whether it was shown.
        fn last(&self) -> (u64, usize, usize, bool) {
            let frame = self.timeline.frames.back().expect("a frame");
            let (inputs, gestures) = (frame.inputs.len(), frame.gestures.len());
            (frame.number, inputs, gestures, frame.presented)
        }
    }

    #[test]
    fn a_lost_frame_leaves_its_causes_to_the_next_one() {
        let mut app = App::new();
        app.tells_frame(1, 0, None);
        app.tells_input(1);
        assert!(!app.tells_time_came(5_000));
        app.tells_frame(2, 10_000, Some((1, 1)));
        assert_eq!(app.last(), (2, 1, 1, true));

        app.loses(2);
        assert_eq!(app.last(), (2, 1, 1, false), "it is the same frame");
        app.tells_input(2);
        app.tells_frame(3, 20_000, Some((1, 2)));
        assert_eq!(app.last(), (3, 2, 1, true));
        app.tells_frame(4, 30_000, None);
        assert_eq!(app.last(), (4, 0, 0, true));
    }

    /// As one is that was shown before the inspector connected, or whose telling the app dropped.
    #[test]
    fn a_lost_frame_that_was_not_told_before_has_no_place_among_later_ones() {
        let mut app = App::new();
        app.tells_frame(6, 0, None);
        app.tells_frame(8, 10_000, None);
        for unknown in [5, 7] {
            let lost = FrameEvent::new(app.window, unknown, false);
            assert!(!app.timeline.hear(&Event::WindowFrame(Box::new(lost))));
        }
        let numbers: Vec<u64> = app.timeline.frames.iter().map(|told| told.number).collect();
        assert_eq!(numbers, [6, 8]);
    }

    #[test]
    fn a_gesture_that_is_told_after_its_frame_is_that_frames() {
        let mut app = App::new();
        app.tells_frame(1, 10_000, None);
        app.tells_frame(2, 20_000, None);
        assert!(app.tells_time_came(20_500), "it came while 2 was built");
        assert_eq!(app.last(), (2, 0, 1, true));
        assert_eq!(app.timeline.frames[0].gestures, [] as [GestureTurn; 0]);

        assert!(!app.tells_time_came(25_000), "no frame holds it yet");
        app.tells_frame(3, 30_000, None);
        assert_eq!(app.last(), (3, 0, 1, true));
    }

    #[test]
    fn a_frame_says_how_many_events_the_app_dropped_before_it() {
        let mut app = App::new();
        for missed in [2, 3] {
            let gap = Event::EventsGap(GapEvent::new(missed));
            assert!(!app.timeline.hear(&gap));
        }
        app.tells_frame(9, 0, None);
        app.tells_frame(10, 10_000, None);
        let missed: Vec<u64> = app.timeline.frames.iter().map(|told| told.missed).collect();
        assert_eq!(missed, [5, 0]);
    }

    /// The GPU answers after a frame was told: its time comes with a later frame and is the
    /// earlier one's. A time for a frame that is not among them changes none.
    #[test]
    fn a_gpu_time_that_a_later_frame_brings_is_the_earlier_frames() {
        let mut app = App::new();
        app.tells_frame(1, 0, None);
        app.tells_frame(2, 10_000, None);
        let mut third = FrameEvent::new(app.window, 3, true);
        third.gpu = Some(FrameGpuTime::new(1, 700));
        assert!(app.timeline.hear(&Event::WindowFrame(Box::new(third))));
        let timed: Vec<Option<u64>> = app.timeline.frames.iter().map(|told| told.gpu_us).collect();
        assert_eq!(timed, [Some(700), None, None]);

        // The frame is told again, with the time of one the inspector never heard of.
        let mut again = FrameEvent::new(app.window, 3, true);
        again.gpu = Some(FrameGpuTime::new(40, 900));
        assert!(app.timeline.hear(&Event::WindowFrame(Box::new(again))));
        let timed: Vec<Option<u64>> = app.timeline.frames.iter().map(|told| told.gpu_us).collect();
        assert_eq!(timed, [Some(700), None, None]);

        // One that brings a time and nothing new of itself still changed the frames.
        let mut known = FrameEvent::new(app.window, 3, true);
        known.gpu = Some(FrameGpuTime::new(2, 300));
        assert!(app.timeline.hear(&Event::WindowFrame(Box::new(known))));
        assert_eq!(app.timeline.frames[1].gpu_us, Some(300));
    }

    /// A frame whose build was in time is late where its raster alone took longer than the display
    /// shows a frame. The present waits for the display, so it is no part of that.
    #[test]
    fn a_frame_is_late_where_its_raster_worked_longer_than_a_frame_is_shown() {
        let mut app = App::new();
        let mut tells = |number: u64, took_us: u64, present_us: Option<u64>| {
            let mut frame = FrameEvent::new(app.window, number, true);
            let mut work = FrameWork::new(number * 20_000, 1_000);
            work.period_us = Some(16_000);
            frame.work = Some(work);
            let mut raster = FrameRaster::new(took_us, 0);
            raster.steps.present_us = present_us;
            frame.raster = Some(raster);
            assert!(app.timeline.hear(&Event::WindowFrame(Box::new(frame))));
        };
        tells(1, 16_000, None);
        tells(2, 16_001, None);
        tells(3, 30_000, Some(15_000));
        tells(4, 30_000, Some(13_999));
        let late = app.timeline.frames.iter();
        let late = late.map(|told| (told.is_late(), told.is_late_in_raster()));
        assert_eq!(
            late.collect::<Vec<_>>(),
            [(false, false), (true, true), (false, false), (true, true)]
        );
    }
}
