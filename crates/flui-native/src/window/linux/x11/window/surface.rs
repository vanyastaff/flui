//! An X11 window's surface target and its redraw requester, which the engine and other threads hold.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, WindowHandle,
    XcbWindowHandle,
};

use super::present_events::PresentEvents;
use crate::owner::frame_asked::FrameAsked;
use crate::owner::linux::x11::{Doorbell, DriverConnection};
use crate::owner::window_delivery::Retirement;

/// An X11 window's surface target (ADR-0254 §5): the connection a graphics
/// driver has to itself as its display and the window as its window, until
/// the window's retirement.
pub(super) struct X11Surface {
    pub(super) driver: Arc<DriverConnection>,
    pub(super) xid: NonZeroU32,
    pub(super) visual: Option<NonZeroU32>,
    /// Where each present is told of before it is made.
    pub(super) presents: PresentEvents,
    /// Wakes the loop for a frame that has room by what the renderer did not
    /// present.
    pub(super) doorbell: Doorbell,
    pub(super) retirement: Retirement,
}

impl HasWindowHandle for X11Surface {
    #[expect(
        unsafe_code,
        reason = "a raw window handle is borrowed for as long as the target lives"
    )]
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        if self.retirement.is_retired() {
            return Err(HandleError::Unavailable);
        }
        let mut handle = XcbWindowHandle::new(self.xid);
        handle.visual_id = self.visual;
        // SAFETY: the X window lives until the window's retirement has let go
        // of its handler (`X11Window::retire` destroys it in the retirement's
        // completion), and the handler owns the renderer that holds this
        // target and every surface made from the handle; once retirement has
        // started, no handle is handed out.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xcb(handle)) })
    }
}

impl HasDisplayHandle for X11Surface {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        if self.retirement.is_retired() {
            return Err(HandleError::Unavailable);
        }
        self.driver.display_handle()
    }
}

impl X11Surface {
    /// The window's next frame has room that no completion tells of.
    fn end_wait_for_room(&self) {
        if self.retirement.is_retired() {
            return;
        }
        if let Err(error) = self.doorbell.ring() {
            tracing::debug!(%error, "a frame waits its grace out for room it has");
        }
    }
}

impl flui_platform::SurfaceTarget for X11Surface {
    /// X11 has no frame callback to arm, and this returns at once. The frame is kept
    /// by the number the driver gives its present, until the server says when it
    /// showed that one (`PresentEvents`).
    fn pre_present_notify(
        &self,
        frame: Option<flui_foundation::FrameStamp>,
        statistics: flui_platform::SwapChainStatistics,
    ) {
        if self.retirement.is_retired() {
            return;
        }
        self.presents.presenting(frame, statistics);
    }

    /// The window's next frame starts once the server completed enough presents
    /// of the swap chain (`WindowPresents::hold`).
    fn swap_chain_notify(&self, chain: Option<flui_platform::NewSwapChain>) {
        let waits = (chain.as_ref()).is_none_or(|chain| chain.mode.waits_for_refresh());
        let latency = chain.map(|chain| chain.latency);
        self.presents.swap_chain(latency, waits);
    }

    /// The frame keeps the room it started with until it is presented, and the next
    /// one waits for room of its own.
    fn frame_sent_notify(&self, frame: flui_foundation::FrameStamp) {
        self.presents.sent(frame);
    }

    /// The room the frame kept is the next one's.
    fn frames_settled_notify(&self, settled: flui_platform::SettledFrames) {
        if self.presents.settled(settled) {
            self.end_wait_for_room();
        }
    }

    /// A tick has the room of the swap chain no frame of the window needs.
    fn tick_has_room(&self, interval: Duration) -> bool {
        self.presents.tick_has_room(interval)
    }

    fn tick_settled_notify(&self) {
        if self.presents.tick_settled() {
            self.end_wait_for_room();
        }
    }

    /// What the window's next frame needs is guessed by what this one took.
    fn frame_gpu_time_notify(&self, time: flui_foundation::GpuFrameTime) {
        self.presents.gpu(time);
    }

    /// Records the keep and changes nothing else: a window still open keeps
    /// showing and taking input. Its retirement, whichever way it comes (a
    /// user's close, a command, the platform's release at quit), then unmaps
    /// the X window instead of destroying it (`X11Window::retire`), and this
    /// target, leaked, keeps the connections the window and the surface's
    /// display live on. A keep after the retirement destroyed the window, or
    /// after another client did, does nothing.
    fn keep_past_close(&self) {
        let _first = self.retirement.keep_past_close();
    }
}

/// An X11 window's redraw requester: any thread marks the window and rings
/// the loop's doorbell. It holds no window, so a requester a waker keeps
/// never keeps a closed window alive.
pub(super) struct X11Redraw {
    pub(super) asked: Arc<FrameAsked>,
    pub(super) doorbell: Doorbell,
    pub(super) retirement: Retirement,
}

impl flui_platform::RedrawRequester for X11Redraw {
    fn request_redraw(&self) {
        if self.retirement.is_retired() {
            return;
        }
        self.asked.ask();
        if let Err(error) = self.doorbell.ring() {
            tracing::error!(%error, "a frame request could not wake the X11 loop");
        }
    }
}
