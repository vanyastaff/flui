//! The Present events a window hears: the server's completion of each frame
//! the GPU driver presents to it, matched to the frame
//! (`presented::PresentsInFlight`) and reported on the event timeline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameLatency, FrameStamp, GpuFrameTime};
use flui_platform::{FramePresented, SwapChainStatistics};
use x11rb::connection::Connection as _;
use x11rb::protocol::present::{
    self, CompleteKind, CompleteMode, CompleteNotifyEvent, ConnectionExt as _, EventMask,
};
use x11rb::protocol::xproto;

use crate::owner::frame_hold::Begun;
use crate::owner::frame_lead::ChainState;
use crate::owner::frame_times::{FrameTimes, FramesTook};
use crate::owner::frame_timing::{PresentationReports, instant_of, rebased};
use crate::owner::linux::monotonic;
use crate::window::linux::x11::presented::{Answer, Completion, PresentCount, PresentsInFlight};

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
    /// How long the window's frames take.
    times: Arc<CrossThreadMutex<FrameTimes>>,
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
            times: Arc::default(),
            reports,
        })
    }

    /// The renderer has another swap chain, which holds `latency` presents, or none.
    /// Any thread.
    pub(super) fn swap_chain(&self, latency: Option<FrameLatency>) {
        self.in_flight.lock().swap_chain(latency);
    }

    /// What the renderer's swap chain holds.
    pub(super) fn chain_state(&self) -> ChainState {
        self.in_flight.lock().chain_state()
    }

    /// When the refresh of the newest present taken began.
    pub(super) fn refreshed(&self) -> Option<Instant> {
        let refreshed = self.in_flight.lock().refreshed()?;
        instant_of(monotonic(), refreshed)
    }

    /// The renderer is about to present `frame` to the window, from the swap
    /// chain `statistics` counts the presents of. Any thread.
    pub(super) fn presenting(&self, frame: Option<FrameStamp>, statistics: SwapChainStatistics) {
        self.reports.presenting(frame);
        if let Some(frame) = frame {
            self.times.lock().presents(frame, Instant::now());
        }
        if let SwapChainStatistics::Presents(made) = statistics {
            self.in_flight.lock().presenting(made, frame, monotonic());
        }
    }

    /// A frame of the window has `begun`.
    pub(super) fn frame_starts(&self, begun: Begun) {
        self.times.lock().starts(begun.start);
    }

    /// How long the GPU took for a frame.
    pub(super) fn gpu(&self, time: GpuFrameTime) {
        self.times.lock().gpu(time);
    }

    /// What the window's frames took that were measured since the last call.
    pub(super) fn frames_took(&self) -> FramesTook {
        self.times.lock().take()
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
            mapped,
            ust: Duration::from_micros(event.ust),
        };
        let answer = self.in_flight.lock().completed(completion, now);
        match answer {
            Answer::Taken { present, frame } => {
                if let Some(shown) = frame {
                    self.reports
                        .report(FramePresented::new(shown.frame, rebased(now, shown.at)));
                }
                Completed::Taken {
                    present,
                    reported: frame.is_some(),
                }
            }
            Answer::Nothing => Completed::Nothing,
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

    /// The newest present the server has not completed, where it will tell when
    /// it does.
    pub(super) fn on_its_way(&self) -> Option<PresentCount> {
        self.in_flight.lock().on_its_way()
    }
}

/// What came of a completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Completed {
    /// Nothing: it is of no present the window holds.
    Nothing,
    /// The window holds `present`.
    Taken {
        present: PresentCount,
        /// It put a frame on the screen, and the window's next frame request
        /// says when.
        reported: bool,
    },
    /// The driver's completions name no frame of the window, which hears no
    /// more of them.
    NamesNoFrame,
}
