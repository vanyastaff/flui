//! An X11 window answering the window manager that resizes it: the XSync
//! counters it sets, at the instants `resize_sync::ResizeSync` says, and the
//! frame it draws between them.

use std::time::Instant;

use flui_foundation::panic::FirstPanic;
use x11rb::connection::Connection as _;
use x11rb::protocol::sync::{self as xsync, ConnectionExt as _};

use super::{PresentEvents, X11Window, X11Windows};
use crate::owner::frame_hold::FrameHold;
use crate::owner::frame_pace::FramePace;
use crate::owner::frame_timing::{frame_request_now, frame_request_of};
use crate::window::linux::x11::presented::PresentCount;
use crate::window::linux::x11::resize_sync::CounterWrites;

impl X11Window {
    /// Set the window's counters to `writes`, where it has counters, and send
    /// them at once: the GPU driver may present on a connection of its own,
    /// so a compositor that reads the extended counter sees a frame begin
    /// before the frame is handed to the GPU, and end as soon as its handler
    /// returns.
    pub(super) fn write_counters(&self, writes: CounterWrites) {
        let Some(counters) = self.counters else {
            return;
        };
        let writes = [
            (counters.basic, writes.basic),
            (counters.extended, writes.extended),
        ];
        let mut sent = false;
        for (counter, value) in writes {
            let Some(value) = value else {
                continue;
            };
            let (hi, lo) = value.halves();
            match self
                .xcb()
                .sync_set_counter(counter, xsync::Int64 { hi, lo })
            {
                Ok(_) => sent = true,
                Err(error) => {
                    tracing::debug!(%error, "cannot set an X11 window's resize counter");
                }
            }
        }
        if sent && let Err(error) = self.xcb().flush() {
            tracing::debug!(%error, "cannot send an X11 window's resize counter");
        }
    }

    /// Deliver the frame the window asked for, if it did, is open and its swap
    /// chain does not hold it back; else the window goes on asking. A
    /// synchronised resize waiting for it is answered once the server shows
    /// it, or after it where nothing will tell that, and the extended counter
    /// a window manager that synchronises frames (`paced`) reads is odd while
    /// it draws, on every exit of the handler: one that panicked leaves
    /// neither a resize waiting nor a window the compositor stops showing.
    /// The handler's panic goes on after.
    pub(super) fn deliver_frame(&self, paced: bool) {
        let now = Instant::now();
        if self.closed.get() || self.asked_frame(now) != Some(FrameHold::Free) {
            return;
        }
        let _wanted = self.asked.take();
        let period =
            (self.display_snapshot()).and_then(|displays| self.cell.refresh_period(&displays));
        let pace = period.map(|period| FramePace::of(period, self.saves_energy()));
        let begun = self.room_wait.borrow_mut().starts(pace, now);
        if let Some(presents) = &self.presents {
            presents.frame_starts(begun);
        }
        let request = frame_request_of(begun, frame_request_now);
        let (frame, begun) = self.resize_sync.borrow_mut().frame_begins(paced);
        self.write_counters(begun);
        let request = if self.exposed.take() {
            request.content_lost()
        } else {
            request
        };
        let mut failure = FirstPanic::new();
        failure.contain(|| self.delivery.dispatch_frame(request));
        let on_its_way = self.present_on_its_way();
        let ended = self
            .resize_sync
            .borrow_mut()
            .frame_ends(frame, on_its_way, Instant::now());
        // A window the handler closed has nothing left to synchronise.
        if !self.closed.get() {
            self.write_counters(ended);
        }
        failure.resume();
    }

    /// The newest present of the window the server has not completed, where it
    /// will tell when it does. As a frame's handler returns that is the frame's
    /// own: the raster executor runs on this thread on X11 (ADR-0305 §10).
    fn present_on_its_way(&self) -> Option<PresentCount> {
        self.presents.as_ref().and_then(PresentEvents::on_its_way)
    }

    /// The window read the server, and has a frame to draw for it where
    /// `frame_asked`: a synchronised resize whose configure it met is answered
    /// where it is due.
    pub(super) fn resize_read(&self, frame_asked: bool) {
        let on_its_way = self.present_on_its_way();
        let writes = self
            .resize_sync
            .borrow_mut()
            .read(frame_asked, on_its_way, Instant::now());
        self.write_counters(writes);
    }

    /// No completion will name the window's presents.
    pub(super) fn presents_untold(&self) {
        let writes = self.resize_sync.borrow_mut().never_told();
        self.write_counters(writes);
    }

    /// The server shows the window's present `present`.
    pub(super) fn present_shown(&self, present: PresentCount) {
        let writes = self.resize_sync.borrow_mut().shown(present);
        self.write_counters(writes);
    }
}

impl X11Windows {
    /// Each window whose resize waited until `now` for a frame the server did
    /// not show answers it.
    pub(super) fn answer_overdue_resizes(&self, now: Instant) {
        for window in self.roster.walk() {
            let writes = window.resize_sync.borrow_mut().overdue(now);
            window.write_counters(writes);
        }
    }

    /// The earliest instant a window answers a resize whose frame is not
    /// shown.
    pub(super) fn earliest_resize_deadline(&self) -> Option<Instant> {
        self.roster
            .walk()
            .filter_map(|window| window.resize_sync.borrow().deadline())
            .min()
    }
}
