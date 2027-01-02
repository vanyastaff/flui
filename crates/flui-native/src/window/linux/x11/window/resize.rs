//! An X11 window answering the window manager that resizes it: the XSync
//! counters it sets, at the instants `resize_sync::ResizeSync` says, and the
//! frame it draws between them.

use std::time::Instant;

use flui_foundation::panic::FirstPanic;
use x11rb::connection::Connection as _;
use x11rb::protocol::sync::{self as xsync, ConnectionExt as _};

use super::{X11Window, X11Windows};
use crate::owner::frame_hold::FrameHold;
use crate::owner::frame_pace::FramePace;
use crate::owner::frame_timing::{frame_request_now, frame_request_of};
use crate::window::linux::x11::presented::PresentCount;
use crate::window::linux::x11::resize_sync::{CounterWrites, DrawnFrame};
use crate::window::linux::x11::window_presents::OnItsWay;

impl X11Window {
    /// Set the window's counters to `writes`, where it has counters, and send
    /// them at once: a window manager holds the window's next size back for them.
    fn write_counters(&self, writes: CounterWrites) {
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
    /// it, or after it where nothing will tell that, on every exit of the
    /// handler: one that panicked leaves no resize waiting past its limit. The
    /// handler's panic goes on after.
    pub(super) fn deliver_frame(&self) {
        let now = Instant::now();
        if self.closed.get() || self.asked_frame(now) != Some(FrameHold::Free) {
            return;
        }
        let _wanted = self.asked.take();
        let period =
            (self.display_snapshot()).and_then(|displays| self.cell.refresh_period(&displays));
        let pace = period.map(|period| FramePace::of(period, self.saves_energy()));
        let begun = self.room_wait.borrow_mut().start_frame(pace, now);
        self.presents.on_frame_started(begun, now);
        let request = frame_request_of(begun, frame_request_now);
        // A resize whose frame ended without a present waits for this one. The renderer told
        // of it before it asked the window for this one; where a renderer that is given up
        // settled the frame, the request waits for a later one, or for its limit.
        self.follow_sent_frame();
        let repainted = self.resize_sync.borrow_mut().frame_begins();
        let request = if self.exposed.take() {
            request.content_lost()
        } else {
            request
        };
        let drawn = self.presents.drawn();
        let mut failure = FirstPanic::new();
        failure.contain(|| self.delivery.dispatch_frame(request));
        self.presents.window_rests();
        let drawn_frame = self
            .presents
            .drawn_since(drawn, self.asked.since().is_some());
        let ended =
            self.resize_sync
                .borrow_mut()
                .frame_ends(repainted, drawn_frame, Instant::now());
        // A window the handler closed has nothing left to synchronise.
        if !self.closed.get() {
            self.write_counters(ended);
        }
        failure.resume();
    }

    /// A synchronised resize that waits for the renderer to present a frame waits for that
    /// present, once it is made, or for the next frame, where that one ended without.
    pub(super) fn follow_sent_frame(&self) {
        let Some(frame) = self.resize_sync.borrow().awaits_present_of() else {
            return;
        };
        let became = self.presents.became_of(frame);
        if became != DrawnFrame::By(Some(OnItsWay::Frame(frame))) {
            let writes = (self.resize_sync.borrow_mut()).frame_became(became, Instant::now());
            self.write_counters(writes);
        }
    }

    /// The window read the server, and has a frame to draw for it where
    /// `frame_asked`: a synchronised resize whose configure it met is answered
    /// where it is due.
    pub(super) fn resize_read(&self, frame_asked: bool) {
        // The renderer may have presented a frame since the loop last heard of it: a request
        // that waits for it and one that waits for its present wait for the same.
        self.follow_sent_frame();
        let last = self.presents.became_of_last();
        let writes = self
            .resize_sync
            .borrow_mut()
            .read(frame_asked, last, Instant::now());
        self.write_counters(writes);
    }

    /// No completion will name the window's presents.
    pub(super) fn stop_tracking_presents(&self) {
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
    /// not show answers it, once it followed what became of that frame.
    pub(super) fn follow_resizes(&self, now: Instant) {
        for window in self.roster.walk() {
            window.follow_sent_frame();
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
