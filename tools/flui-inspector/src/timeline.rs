//! The last frames of the window that is followed, each with what it took and what led to it, as
//! the app tells them unasked.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use flui_driver::protocol::act::JournalSpan;
use flui_driver::protocol::events::{Event, FrameEvent, FrameWork};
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
    /// What it took; `None` where nothing was built, laid out or painted for it.
    pub(crate) work: Option<FrameWork>,
    /// The inputs that were delivered since the last frame that reached the screen.
    pub(crate) inputs: Vec<JournalEntry>,
    /// How many came before `inputs` and are not kept.
    pub(crate) earlier_inputs: u64,
    /// What came of the gestures in that time.
    pub(crate) gestures: Vec<GestureTurn>,
    /// The app's code that ran in that time, by its place in the app's trail.
    pub(crate) trail: Option<TrailSpan>,
}

impl Frame {
    /// Whether it took longer than the display shows a frame.
    pub(crate) fn is_late(&self) -> bool {
        self.work.and_then(|work| work.is_late()) == Some(true)
    }

    /// Whether an input led to it.
    pub(crate) fn has_input(&self) -> bool {
        !self.inputs.is_empty() || self.earlier_inputs > 0
    }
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
    /// Told since the last frame that reached the screen.
    inputs: VecDeque<JournalEntry>,
    gestures: VecDeque<GestureTurn>,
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
                self.add_frame(told);
                return true;
            }
            Event::InputEntryAdded(told) if told.window == window => {
                keep_last(&mut self.inputs, told.entry.clone());
            }
            Event::RecordingRow(told) if told.window == window => {
                if let Some(turn) = self.turn_of(told) {
                    keep_last(&mut self.gestures, turn);
                }
            }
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

    fn add_frame(&mut self, told: &FrameEvent) {
        // One that turned out not to have reached the screen is told a second time, and nothing
        // new of it.
        let known = self.frames.iter_mut().rev();
        if let Some(known) = known.into_iter().find(|frame| frame.number == told.frame) {
            Arc::make_mut(known).presented = told.presented;
            return;
        }
        let inputs: Vec<JournalEntry> = told.inputs.map_or_default(|span| {
            let within = |entry: &&JournalEntry| (span.from..=span.to).contains(&entry.seq);
            self.inputs.iter().filter(within).cloned().collect()
        });
        let painted_us = told
            .work
            .map(|work| work.began_us.saturating_add(work.took_us));
        // One that came while the frame waited for its turn to be shown is the next one's.
        let is_in_it = |turn: &GestureTurn| painted_us.is_some_and(|at| turn.time_us <= at);
        let gestures = self.gestures.iter().filter(|turn| is_in_it(turn));
        let frame = Frame {
            number: told.frame,
            presented: told.presented,
            work: told.work,
            earlier_inputs: told
                .inputs
                .map_or(0, length)
                .saturating_sub(inputs.len() as u64),
            gestures: gestures.cloned().collect(),
            inputs,
            trail: told.trail,
        };
        // What a frame that was not shown holds, the next one shows, and is told of too.
        if told.presented {
            self.gestures.retain(|turn| !is_in_it(turn));
            if let Some(span) = told.inputs {
                self.inputs.retain(|entry| entry.seq > span.to);
            }
        }
        if self.frames.len() == KEPT {
            self.frames.pop_front();
        }
        self.frames.push_back(Arc::new(frame));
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
    /// The place of the frame `number`, or of the last one before it.
    pub(crate) fn place_of(&self, number: u64) -> Option<usize> {
        self.frames
            .partition_point(|frame| frame.number <= number)
            .checked_sub(1)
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
