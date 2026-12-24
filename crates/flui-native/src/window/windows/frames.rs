//! When a window's frame is asked for, and when it starts.
//!
//! A shown window asks with an invalidation ([`FramePost`]) and draws when the
//! system tells it to paint. Its frame starts once the renderer's swap chain has room
//! for the present it ends with, and as late before its refresh as the window's frames
//! allow (ADR-0514): the main loop holds the paint back until then
//! (`owner::windows::room`), and a paint another loop dispatches waits in the
//! window's procedure (ADR-0495). The frame then reads the input that arrived in
//! the meantime, and nothing in it waits for the display.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use flui_platform::FrameRequest;
use web_time::Instant;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};

use super::frame_timing::{RefreshTiming, refresh_timing};
use super::proc::{REQUEST_FRAME, WindowContext, WindowPost};
use crate::owner::frame_asked::FrameAsked;
use crate::owner::frame_hold::{Begun, FrameHold, RoomWait};
use crate::owner::frame_lead::{Asked, ChainState};
use crate::owner::frame_pace::FramePace;
use crate::owner::frame_timing::frame_request_of;
use crate::owner::windows::WindowIdentity;
use crate::owner::windows::control::OwnerQueue;
use crate::owner::windows::room::{HeldPaint, SwapChainRoom};

/// How long a window's procedure waits for room at a time: a few refreshes, so
/// that a swap chain which gives none for its whole grace holds the input of a
/// loop that is not the main one no longer than this.
const ROOM_SLICE: Duration = Duration::from_millis(50);

/// A window's frame requests, from any thread.
///
/// A window that is shown and not minimized is invalidated, and Win32 folds
/// every invalidation before its paint into one `WM_PAINT`. Win32 paints
/// neither a hidden window nor a minimized one, whose client area is empty:
/// those get [`REQUEST_FRAME`] posted through a [`WindowPost`], so a burst of
/// wakes is one frame there too and never fills the thread's queue. Their
/// frame is what earns a deferred window its reveal, and what polls the tasks
/// woken while nobody sees the window.
///
/// The visibility is read without holding the window: one hidden or restored
/// on its thread between the read and the request gets one frame request of
/// the other kind as well, an invalidation nothing paints or a posted frame
/// beside its paint. That costs at most one extra frame, never a lost one.
#[derive(Clone, Debug)]
pub(crate) struct FramePost {
    post: WindowPost,
    asked: Arc<FrameAsked>,
}

impl FramePost {
    pub(crate) fn new(hwnd: HWND, identity: WindowIdentity, queue: OwnerQueue) -> Self {
        Self {
            post: WindowPost::new(hwnd, identity, REQUEST_FRAME, queue),
            asked: Arc::default(),
        }
    }

    /// Ask for a frame of the window.
    pub(crate) fn request(&self) {
        self.asked.ask();
        let hwnd = HWND(self.post.hwnd as *mut _);
        // SAFETY: plain queries of a window handle with no pointer arguments,
        // legal from any thread; for a window that is already gone they
        // answer false, which leaves nothing to paint.
        let painted = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
        if painted {
            // SAFETY: as above; an invalidation of a window that closed
            // meanwhile fails and draws nothing.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            // A drag loop resting in OLE dispatches no paint: its pacing
            // paints the window once knocked.
            self.post.queue.wake_modal();
        } else {
            self.post.ask();
        }
    }

    /// The window took the posted request.
    pub(super) fn taken(&self) {
        self.post.taken();
        self.asked.take();
    }
}

/// The wait of one window's frames for its swap chain.
#[derive(Debug, Default)]
pub(crate) struct FrameRoom {
    /// The chain's room, shared with the surface the renderer presents to.
    chain: Arc<SwapChainRoom>,
    wait: RefCell<RoomWait>,
    /// How the frame started that the window is about to be asked for.
    started: Cell<Option<Begun>>,
}

impl FrameRoom {
    pub(crate) fn of(chain: Arc<SwapChainRoom>) -> Self {
        Self {
            chain,
            wait: RefCell::default(),
            started: Cell::default(),
        }
    }

    /// When a refresh of the display the window is on began, the newest its chain told.
    #[cfg(test)]
    pub(super) fn refreshed(&self) -> Option<Instant> {
        self.chain.refreshed()
    }

    /// What holds back a frame asked for at `now` and `wanted` since then: nothing where
    /// it `presents` none.
    fn hold(&self, presents: bool, wanted: Option<Instant>, now: Instant) -> FrameHold {
        let mut wait = self.wait.borrow_mut();
        if presents {
            return self.chain.holds(&mut wait, wanted, now);
        }
        let asked = Asked {
            chain: ChainState::Unawaited,
            refreshed: None,
            left: None,
            taken_before: Duration::ZERO,
            wanted,
            drawn_between: false,
        };
        wait.hold(asked, [], now)
    }

    /// A frame starts at `now` in a window of that `pace`: with room in the chain, or without
    /// once its grace is over.
    fn starts(&self, now: Instant, pace: Option<FramePace>) {
        let begun = self.wait.borrow_mut().starts(pace, now);
        self.started.set(Some(begun));
        self.chain.frame_starts(begun, now);
    }
}

/// The request of a frame that starts now as `begun` says, where that knows its refresh; with the
/// compositor's last and next one, where the desktop window manager reports them, and the event
/// clock's reading otherwise.
fn frame_request(begun: Option<Begun>) -> FrameRequest {
    let otherwise = || {
        compositor_refresh().map_or_else(crate::frame_request_now, |timing| {
            crate::frame_request_timed(timing.since_refresh, Some(timing.until_refresh))
        })
    };
    match begun {
        Some(begun) => frame_request_of(begun, otherwise),
        None => otherwise(),
    }
}

/// The compositor's last and next refresh around now, from the desktop window manager's timing
/// report and the performance counter it is measured on (ADR-0347). `None` when the window manager
/// is not compositing (it has no timing to report) or the report cannot be placed.
fn compositor_refresh() -> Option<RefreshTiming> {
    use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    let mut info = DWM_TIMING_INFO {
        cbSize: u32::try_from(std::mem::size_of::<DWM_TIMING_INFO>()).ok()?,
        ..DWM_TIMING_INFO::default()
    };
    let (mut now, mut frequency) = (0_i64, 0_i64);
    // SAFETY: `info` is an initialized structure whose `cbSize` is its size, which the call fills
    // in; a null window handle asks for the system-wide timing, which needs no window to be alive.
    // The counter calls write one `i64` each through pointers to initialized locals.
    unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &raw mut info).ok()?;
        QueryPerformanceCounter(&raw mut now).ok()?;
        QueryPerformanceFrequency(&raw mut frequency).ok()?;
    }
    refresh_timing(
        u64::try_from(now).ok()?,
        info.qpcVBlank,
        info.qpcRefreshPeriod,
        u64::try_from(frequency).ok()?.try_into().ok()?,
    )
}

impl WindowContext {
    /// Runs this window's frame callback; its callbacks count it on the
    /// platform only if one is registered to run. The request carries the
    /// refresh the frame follows and the one it is for, the compositor's last
    /// and next where it waited for none, and the event clock's reading where
    /// DWM reports none either.
    pub(crate) fn request_frame(&self) {
        self.dispatch_frame(frame_request(self.frame_room.started.take()));
    }

    fn dispatch_frame(&self, request: FrameRequest) {
        // One that waits behind a handler, whose frame asked for it, runs before
        // that frame's own dispatch returns. The chain takes the window's thread
        // for idle once the first frame is sent, so a tick may be shown before the
        // second.
        if self.delivery.dispatch_frame(request) {
            self.frame_room.chain.window_rests();
        }
    }

    /// [`Self::request_frame`] for a step of a live resize, which returns with
    /// the frame presented: the window has its new size already, and Win32
    /// waits for no content before it shows it.
    pub(super) fn request_resize_step(&self) {
        self.dispatch_frame(frame_request(self.frame_room.started.take()).resize_step());
    }

    /// The paint of `hwnd`, this context's window, where its frame may not
    /// start at `now` for want of room; `None` where it may.
    pub(super) fn paint_without_room(&self, hwnd: HWND, now: Instant) -> Option<HeldPaint> {
        let (room, wanted) = (&self.frame_room, self.frame_post.asked.since());
        let presents = self.snapshot.presents_frames();
        let FrameHold::Until(until) = room.hold(presents, wanted, now) else {
            return None;
        };
        let awaits_chain = room.wait.borrow().awaits_chain();
        Some(HeldPaint::new(
            hwnd,
            until,
            awaits_chain.then_some(&room.chain),
        ))
    }

    /// Whether a frame of `hwnd`, this context's window, starts now: with room
    /// in its swap chain, waited for up to [`ROOM_SLICE`], or once the frame's
    /// grace is over. The main loop dispatches no paint before its frame may start, so
    /// this waits only where another loop runs: a resize, a menu, a message box. Its wait
    /// counts in ticks of the system clock, some milliseconds each, so a frame does not
    /// wait for its time there, and one that shows a new size would only show it later
    /// ([`RoomWait::starts_early`]).
    /// `false` leaves the window its paint, which that loop is asked for again
    /// after the input that came meanwhile. The messages other threads send are
    /// handled during the wait, so the application's code may run, with nothing
    /// borrowed here, and close the window: `false` too, and `hwnd` may then name
    /// another.
    pub(super) fn starts_frame(&self, hwnd: HWND) -> bool {
        let slice = Instant::now() + ROOM_SLICE;
        while self.still_owns(hwnd) {
            let presents = self.snapshot.presents_frames();
            let now = Instant::now();
            let (room, wanted) = (&self.frame_room, self.frame_post.asked.since());
            let hold = room.hold(presents, wanted, now);
            let early = room.wait.borrow().starts_early();
            let until = match hold {
                FrameHold::Until(until) if !early => until,
                _ => {
                    let period = self.snapshot.refresh_period(&self.displays.published());
                    let saves = self.preferences.saves_energy();
                    self.frame_post.asked.take();
                    room.starts(now, period.map(|period| FramePace::of(period, saves)));
                    return true;
                }
            };
            if slice <= now {
                return false;
            }
            let wait = until.min(slice).saturating_duration_since(now);
            room.chain.wait(wait);
        }
        false
    }

    /// Draws the frame of the size `hwnd`, this context's window, took inside a
    /// move or a resize, in the message that says so, and ends with the frame on
    /// the screen (ADR-0500 §5): the loop then asks for the pointer's newest place
    /// right after a refresh, and the frame of the next size has the whole of the
    /// next one to be drawn in. Waits [`ROOM_SLICE`] at most, for room and for the
    /// screen together. `false` where the frame did not start.
    pub(super) fn draws_step(&self, hwnd: HWND) -> bool {
        let began = Instant::now();
        if !self.starts_frame(hwnd) {
            return false;
        }
        let waited = began.elapsed();
        self.request_resize_step();
        if !self.waits_until_shown(hwnd, ROOM_SLICE.saturating_sub(waited)) {
            self.frame_room.chain.step_skips_display();
        }
        true
    }

    /// The user is about to give `hwnd`, this context's window, another size: what
    /// it drew since the last one, or before the first, is on the screen before
    /// the window takes it, or the frame of the new size would queue behind it.
    pub(super) fn awaits_step(&self, hwnd: HWND) {
        self.waits_until_shown(hwnd, ROOM_SLICE);
    }

    /// Waits until the display shows the last frame of `hwnd`, for `most` at the
    /// longest. `false` without a wait, where the display did not answer the waits
    /// before ([`SwapChainRoom::awaits_display`]). As in [`Self::starts_frame`],
    /// the application's code may run meanwhile and close the window.
    fn waits_until_shown(&self, hwnd: HWND, most: Duration) -> bool {
        let (chain, end) = (&self.frame_room.chain, Instant::now() + most);
        let mut now = Instant::now();
        while self.still_owns(hwnd) && self.snapshot.presents_frames() && !chain.is_empty(now) {
            let due = chain.awaits_display();
            let left = end.saturating_duration_since(now);
            if due && !left.is_zero() {
                chain.wait(left);
                now = Instant::now();
                continue;
            }
            chain.window_rests();
            if due {
                chain.display_is_silent();
            }
            return due;
        }
        true
    }
}
