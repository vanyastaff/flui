//! An X11 window's frame waits for the renderer's swap chain: the server's
//! completions of its presents say how many the chain still holds, those the renderer
//! has yet to make are counted with them (`window_presents::WindowPresents`), and each
//! completion wakes the loop. A frame started without room would end in the driver's
//! wait for a free image, up to a second for a window the server does not draw, with
//! the frames of every window behind it (ADR-0495); one started sooner than its work
//! needs shows older input than it could (ADR-0514).

use std::time::Instant;

use super::{X11Window, X11Windows};
use crate::owner::frame_hold::FrameHold;

impl X11Window {
    /// What holds back the frame the window asked for, at `now`; `None` with
    /// none asked for.
    ///
    /// None waits for the swap chain where the server tells nothing of the window's
    /// presents, and then the time since the last one alone holds it
    /// ([`WindowPresents::on_frame_started`](crate::window::linux::x11::window_presents::WindowPresents::on_frame_started)),
    /// nor for a window that shows nothing, whose frame presents nothing, nor for
    /// the frame a window manager waits for as it resizes the window, which gets a chain
    /// of the new size.
    pub(super) fn asked_frame(&self, now: Instant) -> Option<FrameHold> {
        let wanted = self.asked.since()?;
        let awaits = self.cell.presents_frames() && !self.resize_sync.borrow().awaits_frame();
        let mut wait = self.room_wait.borrow_mut();
        Some(self.presents.hold(&mut wait, awaits, wanted, now))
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
