//! An X11 window's frame waits for room in the renderer's swap chain: the
//! server's completions of its presents say how many the chain still holds
//! (`presented::PresentsInFlight::has_room`), and each one wakes the loop. A
//! frame started without room would end in the driver's wait for a free image,
//! up to a second for a window the server does not draw, with the input of
//! every window behind it (ADR-0495).

use std::sync::atomic::Ordering;
use std::time::Instant;

use super::present_events::PresentEvents;
use super::{X11Window, X11Windows};
use crate::owner::frame_hold::FrameHold;

impl X11Window {
    /// Whether the renderer's swap chain takes the present of a frame started now:
    /// always where the server tells nothing of the window's presents, for a
    /// window that shows nothing, whose frame presents nothing, and for the frame
    /// a window manager waits for as it resizes the window, which gets a chain of
    /// the new size.
    fn has_room(&self) -> bool {
        !self.cell.presents_frames()
            || self.resize_sync.borrow().awaits_frame()
            || self.presents.as_ref().is_none_or(PresentEvents::has_room)
    }

    /// What holds back the frame the window asked for, at `now`; `None` with
    /// none asked for.
    pub(super) fn asked_frame(&self, now: Instant) -> Option<FrameHold> {
        if !self.redraw.load(Ordering::Acquire) {
            return None;
        }
        let room = self.has_room();
        Some(self.room_wait.borrow_mut().hold(room, now))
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
