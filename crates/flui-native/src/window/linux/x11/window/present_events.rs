//! The Present events a window hears: the server's completion of each frame
//! the GPU driver presents to it, matched to the frame
//! (`window_presents::WindowPresents`) and reported on the event timeline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameLatency, FrameStamp, GpuFrameTime};
use flui_platform::{FramePresented, SettledFrames, SwapChainStatistics};
use x11rb::connection::Connection as _;
use x11rb::protocol::present::{
    self, CompleteKind, CompleteMode, CompleteNotifyEvent, ConnectionExt as _, EventMask,
};
use x11rb::protocol::xproto;

use crate::owner::frame_hold::{FrameHold, FrameStart, RoomWait};
use crate::owner::frame_timing::{PresentationReports, instant_of, rebased};
use crate::owner::linux::monotonic;
use crate::window::linux::x11::presented::{Answer, Completion, PresentCount};
use crate::window::linux::x11::resize_sync::DrawnFrame;
use crate::window::linux::x11::window_presents::WindowPresents;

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
    /// What the server names the selection by, `None` where it tells of no present. It ends
    /// with the window.
    selection: Option<present::Event>,
    window: xproto::Window,
    presents: Arc<CrossThreadMutex<WindowPresents>>,
    reports: PresentationReports,
}

impl PresentEvents {
    /// Hear `window`'s completions from here on, the first present's among
    /// them: called as the window is made. None is heard on a server without the
    /// extension (`is_offered`), nor where the connection has no ids left or failed.
    pub(super) fn select(
        xcb: &x11rb::xcb_ffi::XCBConnection,
        window: xproto::Window,
        is_offered: bool,
        reports: PresentationReports,
    ) -> Self {
        let select = || {
            let selection = xcb.generate_id().ok()?;
            xcb.present_select_input(selection, window, EventMask::COMPLETE_NOTIFY)
                .ok()?;
            Some(selection)
        };
        let selection = is_offered.then(select).flatten();
        let presents = match selection {
            Some(_) => WindowPresents::default(),
            None => WindowPresents::untold(),
        };
        Self {
            selection,
            window,
            presents: Arc::new(CrossThreadMutex::new(presents)),
            reports,
        }
    }

    /// The renderer has another swap chain, which holds `latency` presents, or none.
    /// Any thread.
    pub(super) fn swap_chain(&self, latency: Option<FrameLatency>, waits_for_refresh: bool) {
        (self.presents.lock()).swap_chain(latency, waits_for_refresh);
    }

    /// The renderer is about to present `frame` to the window, from the swap
    /// chain `statistics` counts the presents of. Any thread.
    pub(super) fn presenting(&self, frame: Option<FrameStamp>, statistics: SwapChainStatistics) {
        self.reports.presenting(frame);
        let made = match statistics {
            SwapChainStatistics::Presents(made) => Some(made),
            _ => None,
        };
        (self.presents.lock()).presenting(frame, made, Instant::now(), monotonic());
    }

    /// `frame` is on its way to a present that another thread makes.
    pub(super) fn sent(&self, frame: FrameStamp) {
        self.presents.lock().sent(frame);
    }

    /// These frames ended without a present ([`WindowPresents::settled`]). Any thread.
    pub(super) fn settled(&self, settled: SettledFrames) -> bool {
        self.presents.lock().settled(settled)
    }

    /// Whether the renderer may present a tick of its own now
    /// ([`WindowPresents::tick_has_room`]). Any thread.
    pub(super) fn tick_has_room(&self, interval: Duration) -> bool {
        (self.presents.lock()).tick_has_room(Instant::now(), interval)
    }

    /// The tick that had room ended without a present ([`WindowPresents::tick_settled`]).
    /// Any thread.
    pub(super) fn tick_settled(&self) -> bool {
        self.presents.lock().tick_settled()
    }

    /// How long the GPU took for a frame.
    pub(super) fn gpu(&self, time: GpuFrameTime) {
        self.presents.lock().turns.gpu(time);
    }

    /// What holds back a frame `wanted` since then, asked for at `now`
    /// ([`WindowPresents::hold`]).
    pub(super) fn hold(
        &self,
        wait: &mut RoomWait,
        awaits: bool,
        wanted: Instant,
        now: Instant,
    ) -> FrameHold {
        let mut presents = self.presents.lock();
        let refreshed = (presents.refreshed()).and_then(|ust| instant_of(monotonic(), ust));
        presents.hold(wait, awaits, wanted, refreshed, now)
    }

    /// A frame of the window has `frame_start` at `now`.
    pub(super) fn on_frame_started(&self, frame_start: FrameStart, now: Instant) {
        self.presents.lock().on_frame_started(frame_start, now);
    }

    /// The window's thread is done with the frame it started.
    pub(super) fn window_rests(&self) {
        self.presents.lock().turns.window_rests();
    }

    /// The server completed a present of the window, which is `mapped` or not:
    /// the frame it showed is reported, and what the completion says of the
    /// driver answered.
    pub(super) fn completed(
        &self,
        xcb: &x11rb::xcb_ffi::XCBConnection,
        event: &CompleteNotifyEvent,
        mapped: bool,
    ) -> CompletionOutcome {
        let Some(selection) = self.selection else {
            return CompletionOutcome::Nothing;
        };
        if event.kind != CompleteKind::PIXMAP || event.event != selection {
            return CompletionOutcome::Nothing;
        }
        let now = monotonic();
        let completion = Completion {
            serial: event.serial,
            taken: event.mode != CompleteMode::SKIP,
            mapped,
            ust: Duration::from_micros(event.ust),
        };
        let answer = self.presents.lock().completed(completion, now);
        match answer {
            Answer::Taken { present, frame } => {
                if let Some(shown) = frame {
                    self.reports
                        .report(FramePresented::new(shown.frame, rebased(now, shown.at)));
                }
                CompletionOutcome::Taken {
                    present,
                    reported: frame.is_some(),
                }
            }
            Answer::Nothing => CompletionOutcome::Nothing,
            Answer::Foreign => {
                // Every present of such a driver would wake the loop for
                // nothing.
                let _: Result<(), _> = xcb
                    .present_select_input(selection, self.window, EventMask::NO_EVENT)
                    .map(x11rb::cookie::VoidCookie::ignore_error);
                CompletionOutcome::NamesNoFrame
            }
        }
    }

    /// Whether the driver's completions may name the window's frames: not
    /// once one showed that they do not.
    pub(super) fn may_name_frames(&self) -> bool {
        self.presents.lock().may_name_frames()
    }

    /// What became of the frame the window drew last ([`WindowPresents::became_of_last`]).
    pub(super) fn became_of_last(&self) -> DrawnFrame {
        self.presents.lock().became_of_last()
    }

    /// How many frames the window drew, for [`Self::drawn_since`].
    pub(super) fn drawn(&self) -> u64 {
        self.presents.lock().drawn()
    }

    /// What the window drew in the frame it is done with ([`WindowPresents::drawn_since`]).
    pub(super) fn drawn_since(&self, drawn: u64, asks: bool) -> DrawnFrame {
        self.presents.lock().drawn_since(drawn, asks)
    }

    /// What became of `frame`, which was on its way ([`WindowPresents::became_of`]).
    pub(super) fn became_of(&self, frame: FrameStamp) -> DrawnFrame {
        self.presents.lock().became_of(frame)
    }
}

/// What came of a completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompletionOutcome {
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
