//! What the app told unasked while its time line was kept: the inputs that were delivered to the
//! window, and what the GPU held after each of its frames.

use std::collections::VecDeque;
use std::sync::Arc;

use flui_protocol::events::Event;
use flui_protocol::input::{DeviceClass, InputKind};

use super::{EARLY_FACTS, TimeLine};

/// How many inputs a [`TimeLine`] keeps: a mouse that is moved for seconds gives thousands.
pub const KEPT_INPUTS: usize = 16_384;

/// One input that was delivered to the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Input {
    /// Its place in the window's journal of inputs, which rises along them.
    pub seq: u64,
    /// What delivered it.
    pub device: DeviceClass,
    /// What it was.
    pub kind: InputKind,
    /// When it was delivered.
    pub began_us: u64,
}

/// What the event of a frame told that its segment is to say.
#[derive(Debug, Clone, Copy)]
pub(super) struct ToldFrame {
    frame: u64,
    gpu_memory_bytes: u64,
}

impl TimeLine {
    /// Takes in what the app told unasked, and says whether it adds to this time line: an input
    /// that was delivered to the window (`input.entry_added`), or a frame of it (`window.frame`)
    /// after which the app counted what the GPU held.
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
                };
                keep_last(&mut self.inputs, input, KEPT_INPUTS);
                true
            }
            Event::WindowFrame(told) if told.window == self.window => {
                let held = told.raster.and_then(|raster| raster.gpu_memory_bytes);
                let Some(gpu_memory_bytes) = held else {
                    return false;
                };
                let mut newest = self.segments.iter_mut().rev();
                let segment = newest.find(|segment| segment.frame == Some(told.frame));
                if let Some(segment) = segment {
                    Arc::make_mut(segment).gpu_memory_bytes = Some(gpu_memory_bytes);
                } else {
                    let told = ToldFrame {
                        frame: told.frame,
                        gpu_memory_bytes,
                    };
                    keep_last(&mut self.told_frames, told, EARLY_FACTS);
                }
                true
            }
            _ => false,
        }
    }

    /// The inputs that were delivered since the app made its time line, oldest first; none before
    /// the first read, which tells when that was.
    pub fn inputs(&self) -> impl Iterator<Item = Input> + '_ {
        let origin_us = self.origin_us;
        self.inputs.iter().filter_map(move |input| {
            let began_us = input.began_us.checked_sub(origin_us?)?;
            Some(Input { began_us, ..*input })
        })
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
}

/// Puts `new` last in `told`, in the place of the first where it holds `room` already.
fn keep_last<T>(told: &mut VecDeque<T>, new: T, room: usize) {
    if told.len() == room {
        told.pop_front();
    }
    told.push_back(new);
}
