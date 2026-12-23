//! The Present events a window hears: the server's completion of each frame
//! the GPU driver presents to it, matched to the frame
//! (`presented::PresentsInFlight`) and reported on the event timeline.

use std::sync::Arc;

use flui_foundation::FrameStamp;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{FramePresented, SwapChainStatistics};
use x11rb::connection::Connection as _;
use x11rb::protocol::present::{
    self, CompleteKind, CompleteMode, CompleteNotifyEvent, ConnectionExt as _, EventMask,
};
use x11rb::protocol::xproto;

use crate::owner::frame_timing::{PresentationReports, rebased};
use crate::owner::linux::monotonic;
use crate::window::linux::x11::presented::{Answer, Completion, PresentsInFlight};

/// The Present version a connection asks for: 1.0, whose completions carry
/// everything read here.
const PRESENT_VERSION: (u32, u32) = (1, 0);

/// Initialise the Present extension on `xcb`: whether the server has it and
/// answered.
pub(super) fn initialize_present(xcb: &x11rb::xcb_ffi::XCBConnection) -> bool {
    use x11rb::connection::RequestConnection as _;

    let offered = matches!(
        xcb.extension_information(present::X11_EXTENSION_NAME),
        Ok(Some(_))
    );
    offered
        && xcb
            .present_query_version(PRESENT_VERSION.0, PRESENT_VERSION.1)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some()
}

/// The Present events of one window, and the presents its renderer made that
/// they answer.
///
/// The renderer's thread hands each present over, through the window's surface
/// target, and the owner thread hears its completion; both only move a few
/// numbers under the lock.
#[derive(Clone, Debug)]
pub(super) struct PresentEvents {
    /// What the server names the selection by. It ends with the window.
    selection: present::Event,
    window: xproto::Window,
    in_flight: Arc<CrossThreadMutex<PresentsInFlight>>,
    reports: PresentationReports,
}

impl PresentEvents {
    /// Hear `window`'s completions from here on, the first present's among
    /// them: called as the window is made. `None` where the connection has no
    /// ids left or failed.
    pub(super) fn select(
        xcb: &x11rb::xcb_ffi::XCBConnection,
        window: xproto::Window,
        reports: PresentationReports,
    ) -> Option<Self> {
        let selection = xcb.generate_id().ok()?;
        xcb.present_select_input(selection, window, EventMask::COMPLETE_NOTIFY)
            .ok()?;
        Some(Self {
            selection,
            window,
            in_flight: Arc::default(),
            reports,
        })
    }

    /// The renderer is about to present `frame` to the window, from the swap
    /// chain `statistics` counts the presents of. Any thread.
    pub(super) fn presenting(&self, frame: Option<FrameStamp>, statistics: SwapChainStatistics) {
        self.reports.presenting(frame);
        if let SwapChainStatistics::Presents(made) = statistics {
            self.in_flight.lock().presenting(made, frame, monotonic());
        }
    }

    /// The server completed a present of the window, which is `mapped` or not:
    /// the frame it showed is reported, and what the completion says of the
    /// driver answered.
    pub(super) fn completed(
        &self,
        xcb: &x11rb::xcb_ffi::XCBConnection,
        event: &CompleteNotifyEvent,
        mapped: bool,
    ) -> Completed {
        if event.kind != CompleteKind::PIXMAP || event.event != self.selection {
            return Completed::Nothing;
        }
        let now = monotonic();
        let completion = Completion {
            serial: event.serial,
            taken: event.mode != CompleteMode::SKIP,
            ust: std::time::Duration::from_micros(event.ust),
        };
        let answer = self.in_flight.lock().completed(completion, now);
        match answer {
            // The server takes the presents of a window that is not on the
            // screen too, and copies them nowhere.
            Answer::Frame(shown) if mapped => {
                self.reports
                    .report(FramePresented::new(shown.frame, rebased(now, shown.at)));
                Completed::Reported
            }
            Answer::Frame(_) | Answer::NoFrame => Completed::Nothing,
            Answer::Foreign => {
                // Every present of such a driver would wake the loop for
                // nothing.
                let _: Result<(), _> = xcb
                    .present_select_input(self.selection, self.window, EventMask::NO_EVENT)
                    .map(x11rb::cookie::VoidCookie::ignore_error);
                Completed::NamesNoFrame
            }
        }
    }

    /// Whether the driver's completions may name the window's frames: not
    /// once one showed that they do not.
    pub(super) fn may_name_frames(&self) -> bool {
        self.in_flight.lock().may_name_frames()
    }
}

/// What came of a completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Completed {
    /// Nothing: it put no frame of the window on the screen.
    Nothing,
    /// The window's next frame request says when its frame was shown.
    Reported,
    /// The driver's completions name no frame of the window, which hears no
    /// more of them.
    NamesNoFrame,
}
