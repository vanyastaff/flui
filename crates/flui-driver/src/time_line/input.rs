//! What the app told unasked while its time line was kept: the inputs of the window with the frames
//! that followed them, and what the GPU held after each frame.

use std::collections::VecDeque;
use std::sync::Arc;

use flui_protocol::act::JournalSpan;
use flui_protocol::events::Event;
use flui_protocol::input::{DeviceClass, InputKind};

use super::{Bar, EARLY_FACTS, Segment, TimeLine};

/// How many inputs a [`TimeLine`] keeps: a mouse that is moved for seconds gives thousands.
pub const KEPT_INPUTS: usize = 16_384;

/// One input of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Input {
    /// Its place in the window's journal of inputs, which rises along them.
    pub seq: u64,
    /// What it came from.
    pub device: DeviceClass,
    /// What it was.
    pub kind: InputKind,
    /// When the platform observed it, which is before the app was given it where the app was at
    /// work. An input of a slower source may be told after one that was observed later.
    pub began_us: u64,
    /// The first frame that presented once the app had it, by its number; `None` while none did.
    pub frame: Option<u64>,
}

/// What the event of a frame told that its segment is to say.
#[derive(Debug, Clone, Copy)]
pub(super) struct ToldFrame {
    frame: u64,
    gpu_memory_bytes: u64,
}

impl TimeLine {
    /// Takes in what the app told unasked, and says whether it adds to this time line: an input of
    /// the window (`input.entry_added`), a frame of it (`window.frame`) with the inputs it followed
    /// and what the GPU held after it, or that events were dropped (`events.gap`).
    ///
    /// An event may come before the journals are read as far as its frame.
    pub fn tell(&mut self, event: &Event) -> bool {
        match event {
            Event::InputEntryAdded(told) if told.window == self.window => {
                let entry = &told.entry;
                let input = Input {
                    seq: entry.seq,
                    device: entry.device,
                    kind: entry.kind,
                    began_us: entry.time_us,
                    frame: None,
                };
                keep_last(&mut self.inputs, input, KEPT_INPUTS);
                true
            }
            Event::WindowFrame(told) if told.window == self.window => {
                if !told.presented {
                    // One that was lost after it was told of as presented showed nothing: the
                    // next that presents is told with its inputs.
                    return self.lose(told.frame);
                }
                let is_led = told
                    .inputs
                    .is_some_and(|inputs| self.follow(inputs, told.frame));
                let held = told.raster.and_then(|raster| raster.gpu_memory_bytes);
                if let Some(gpu_memory_bytes) = held {
                    self.hold(ToldFrame {
                        frame: told.frame,
                        gpu_memory_bytes,
                    });
                }
                is_led || held.is_some()
            }
            Event::EventsGap(gap) => {
                self.untold = self.untold.saturating_add(gap.missed);
                gap.missed > 0
            }
            _ => false,
        }
    }

    /// The inputs since the app made its time line, in the order it was given them; none before the
    /// first read, which tells when that was.
    pub fn inputs(&self) -> impl Iterator<Item = Input> + '_ {
        let origin_us = self.origin_us;
        self.inputs.iter().filter_map(move |input| {
            let began_us = input.began_us.checked_sub(origin_us?)?;
            Some(Input { began_us, ..*input })
        })
    }

    /// Events of the app that were dropped before this was told them. Any of them may have been an
    /// input or a frame of the window.
    #[must_use]
    pub const fn untold(&self) -> u64 {
        self.untold
    }

    /// Marks `inputs` as those that `frame` followed, and says whether that is new of any.
    fn follow(&mut self, inputs: JournalSpan, frame: u64) -> bool {
        let first = self.inputs.partition_point(|input| input.seq < inputs.from);
        let mut is_led = false;
        for input in self.inputs.range_mut(first..) {
            if input.seq > inputs.to {
                break;
            }
            is_led |= input.frame.is_none();
            input.frame = input.frame.or(Some(frame));
        }
        is_led
    }

    /// Has no input followed by `frame`, and says whether any was.
    fn lose(&mut self, frame: u64) -> bool {
        let mut is_lost = false;
        // It is one of the last.
        let told = self.inputs.iter_mut().rev();
        for input in told.take_while(|input| input.frame.is_none_or(|told| told >= frame)) {
            is_lost |= input.frame.take_if(|told| *told == frame).is_some();
        }
        is_lost
    }

    /// Writes what the GPU held after a frame on its segment, or keeps it for when that is known.
    fn hold(&mut self, told: ToldFrame) {
        let mut newest = self.segments.iter_mut().rev();
        if let Some(segment) = newest.find(|segment| segment.frame == Some(told.frame)) {
            Arc::make_mut(segment).gpu_memory_bytes = Some(told.gpu_memory_bytes);
        } else {
            keep_last(&mut self.told_frames, told, EARLY_FACTS);
        }
    }

    /// What was told already of what the GPU held after `frame`, which is asked once.
    pub(super) fn told_of_frame(&mut self, frame: u64) -> Option<u64> {
        let place = self
            .told_frames
            .iter()
            .position(|told| told.frame == frame)?;
        let told = self.told_frames.remove(place)?;
        Some(told.gpu_memory_bytes)
    }

    /// Lets the inputs go that came before the work of `gone`, a segment that is kept no longer,
    /// but for one whose frame may still be on the time line.
    pub(super) fn forget_the_inputs_before(&mut self, gone: &Segment) {
        let began = gone.bars.iter().map(|bar: &Bar| bar.began_us).min();
        let Some(began_us) = self
            .origin_us
            .zip(began)
            .map(|(origin, began)| origin.saturating_add(began))
        else {
            return;
        };
        let oldest = self.segments.iter().find_map(|segment| segment.frame);
        let is_kept = |frame: u64| oldest.is_none_or(|oldest| oldest <= frame);
        while (self.inputs.front())
            .is_some_and(|input| input.began_us < began_us && !input.frame.is_some_and(is_kept))
        {
            self.inputs.pop_front();
        }
    }
}

/// Puts `new` last in `told`, in the place of the first where it holds `room` already.
fn keep_last<T>(told: &mut VecDeque<T>, new: T, room: usize) {
    if told.len() == room {
        told.pop_front();
    }
    told.push_back(new);
}
