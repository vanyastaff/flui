//! How full a renderer's swap chain is where the system tells of each present that it is done
//! with it, as the X server's completions do.

#![forbid(unsafe_code)]

use flui_foundation::FrameLatency;

use super::frame_lead::ChainState;

/// The presents of one swap chain, numbered from one in the order they were made in.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ChainPresents {
    /// How many it holds between the renderer and the screen.
    holds: u64,
    /// How many were made.
    made: u64,
    /// The number of the newest one that the system is done with. It takes them in their
    /// order, so it is done with those before it too.
    done: u64,
}

impl ChainPresents {
    /// A chain that holds `latency` presents and made none.
    pub(crate) fn new(latency: FrameLatency) -> Self {
        Self {
            holds: u64::from(latency.frames()),
            ..Self::default()
        }
    }

    /// How many presents were made.
    pub(crate) fn made(self) -> u64 {
        self.made
    }

    /// The present of that `number` is being made.
    pub(crate) fn on_present_started(&mut self, number: u64) {
        self.made = number;
    }

    /// The system is done with the present of that `number`.
    pub(crate) fn on_present_finished(&mut self, number: u64) {
        self.done = self.done.max(number);
    }

    /// What it has for the next frame, with so many presents `on_their_way` to it from
    /// another thread.
    pub(crate) fn state(self, on_their_way: usize) -> ChainState {
        let presents = self.presents(on_their_way);
        ChainState::Holds {
            presents: u32::try_from(presents).unwrap_or(u32::MAX),
            room: presents < self.holds,
        }
    }

    /// Whether it has room for `more` presents than it holds and are `on_their_way` to it.
    pub(crate) fn has_room(self, more: u32, on_their_way: usize) -> bool {
        self.presents(on_their_way).saturating_add(more.into()) <= self.holds
    }

    fn presents(self, on_their_way: usize) -> u64 {
        let in_it = self.made.saturating_sub(self.done);
        in_it.saturating_add(u64::try_from(on_their_way).unwrap_or(u64::MAX))
    }
}
