//! An X11 window's frame waits for the renderer's swap chain: the server's
//! completions of its presents say how many the chain still holds
//! (`presented::PresentsInFlight::chain_state`), and each one wakes the loop. A frame
//! started without room would end in the driver's wait for a free image, up to a
//! second for a window the server does not draw, with the input of every window
//! behind it (ADR-0495); one started sooner than its work needs shows older input
//! than it could (ADR-0514).

use std::time::{Duration, Instant};

use super::present_events::PresentEvents;
use super::{X11Window, X11Windows};
use crate::owner::frame_hold::FrameHold;
use crate::owner::frame_lead::{Asked, ChainState};

impl X11Window {
    /// What the renderer's swap chain holds as a frame starts now. None waits for it
    /// where the server tells nothing of the window's presents, for a window that
    /// shows nothing, whose frame presents nothing, nor for the frame a window manager
    /// waits for as it resizes the window, which gets a chain of the new size.
    fn chain_state(&self) -> ChainState {
        if !self.cell.presents_frames() || self.resize_sync.borrow().awaits_frame() {
            return ChainState::Unawaited;
        }
        (self.presents.as_ref()).map_or(ChainState::Unawaited, PresentEvents::chain_state)
    }

    /// What holds back the frame the window asked for, at `now`; `None` with
    /// none asked for.
    pub(super) fn asked_frame(&self, now: Instant) -> Option<FrameHold> {
        let wanted = Some(self.asked.since()?);
        let presents = self.presents.as_ref();
        // The refresh of the newest present that the server took, which left the chain then.
        let refreshed = presents.and_then(PresentEvents::refreshed);
        let asked = Asked {
            chain: self.chain_state(),
            refreshed,
            left: refreshed,
            taken_before: Duration::ZERO,
            wanted,
            drawn_between: false,
        };
        let took = presents.map_or_default(PresentEvents::frames_took);
        Some(self.room_wait.borrow_mut().hold(asked, took, now))
    }
}

impl X11Windows {
    /// The earliest instant a frame held back goes ahead though the server
    /// completed no present.
    pub(super) fn earliest_held_frame(&self, now: Instant) -> Option<Instant> {
        self.roster
            .walk()
            .filter_map(|window| {
                let FrameHold::Until(until) = window.asked_frame(now)? else {
                    return None;
                };
                Some(until)
            })
            .min()
    }

    /// How soon a window can serve a deadline with a frame, at `now`: a window that
    /// asked for none starts one at once, or waits then for its swap chain.
    pub(super) fn first_frame_hold(&self, now: Instant) -> Option<FrameHold> {
        self.roster
            .walk()
            .map(|window| window.asked_frame(now).unwrap_or(FrameHold::Free))
            .min()
    }
}
