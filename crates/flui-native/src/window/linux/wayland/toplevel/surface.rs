//! What a renderer draws a window through: its surface, the display it is on, its
//! frame requests, and the reports of what the compositor showed.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Weak};
use std::time::Duration;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle, WindowHandle,
};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::presentation_time::client::wp_presentation_feedback::{
    self, WpPresentationFeedback,
};

use web_time::Instant;

use super::record::ToplevelRecord;
use crate::owner::frame_timing::{PresentationReports, instant_of, rebased};
use crate::owner::linux::wayland::{LoopWaker, PresentationTime, WaylandState};
use crate::owner::window_delivery::Retirement;
use crate::window::linux::wayland::commits::Callback;
use crate::window::linux::wayland::presented;

/// A window's `wl_surface`, destroyed when the last holder lets go: the
/// window, or a surface target whose swapchain still draws to it.
pub(super) struct SurfaceHandle(pub(super) WlSurface);

impl Drop for SurfaceHandle {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

/// A Wayland window's surface target (ADR-0254 §5).
///
/// It holds the window's surface and the connection, so the handles it
/// hands out name a live `wl_surface` on a connected `wl_display` for as
/// long as it lives. Once the window's retirement started (its close, or
/// the loop's end), both answer `Unavailable`.
pub(super) struct WaylandSurface {
    pub(super) surface: Arc<SurfaceHandle>,
    pub(super) connection: Connection,
    pub(super) queue: QueueHandle<WaylandState>,
    pub(super) record: Arc<ToplevelRecord>,
    pub(super) retirement: Retirement,
    /// Where each commit's presentation is asked for and reported;
    /// `None` where the compositor tells nothing.
    pub(super) presentation: Option<PresentedTo>,
}

/// What a surface's presentation feedback reports to: the clock its
/// times are on, and the window's reports, which its next frame request
/// carries.
#[derive(Clone)]
pub(crate) struct PresentedTo {
    pub(super) time: PresentationTime,
    pub(super) reports: PresentationReports,
}

/// One commit's presentation feedback: where it reports, and the frame
/// the commit shows, which its report names. The user data of each
/// `wp_presentation_feedback`, so a report goes to the frame of its own
/// commit, never to the newest one made.
pub(crate) struct PresentedCommit {
    to: PresentedTo,
    /// The window's record, whose feedbacks keep the frame by `number`.
    record: Arc<ToplevelRecord>,
    /// The feedback's number among the surface's
    /// ([`presented::CommitFeedbacks`]).
    number: u64,
}

/// A frame callback's user data: the window's record, and what the callback
/// says when it is answered.
pub(crate) struct ArmedCallback {
    record: Arc<ToplevelRecord>,
    callback: Callback,
}

impl HasWindowHandle for WaylandSurface {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        if self.retirement.is_retired() {
            return Err(HandleError::Unavailable);
        }
        wayland_window(&self.surface)
    }
}

/// The `wl_surface` of `surface`, borrowed for as long as that is.
#[expect(
    unsafe_code,
    reason = "a raw window handle is borrowed from the surface its holder keeps alive"
)]
pub(super) fn wayland_window(surface: &SurfaceHandle) -> Result<WindowHandle<'_>, HandleError> {
    let proxy =
        NonNull::new(surface.0.id().as_ptr().cast::<c_void>()).ok_or(HandleError::Unavailable)?;
    let raw = RawWindowHandle::Wayland(WaylandWindowHandle::new(proxy));
    // SAFETY: `proxy` is the `wl_proxy` of the `wl_surface` that `surface`
    // owns and destroys only as it drops, so it outlives the borrow of
    // `surface` the handle carries.
    Ok(unsafe { WindowHandle::borrow_raw(raw) })
}

impl HasDisplayHandle for WaylandSurface {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        if self.retirement.is_retired() {
            return Err(HandleError::Unavailable);
        }
        wayland_display(&self.connection)
    }
}

/// The Wayland host's display connection (ADR-0305 §2): the connection
/// its windows are made on, so its handle is every window target's.
pub(crate) struct WaylandDisplay(pub(crate) Connection);

impl HasDisplayHandle for WaylandDisplay {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        wayland_display(&self.0)
    }
}

impl flui_platform::DisplayConnection for WaylandDisplay {}

/// The `wl_display` of `connection`, borrowed for as long as the
/// connection is.
#[expect(
    unsafe_code,
    reason = "a raw display handle is borrowed from the connection it is made from"
)]
pub(super) fn wayland_display(connection: &Connection) -> Result<DisplayHandle<'_>, HandleError> {
    let backend: wayland_backend::client::Backend = connection.backend();
    let display =
        NonNull::new(backend.display_ptr().cast::<c_void>()).ok_or(HandleError::Unavailable)?;
    let raw = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display));
    // SAFETY: `display` is the `wl_display` of `connection`; libwayland
    // disconnects it only when the last clone of the connection drops,
    // and the borrow cannot outlive the `&Connection` it is made from.
    Ok(unsafe { DisplayHandle::borrow_raw(raw) })
}

impl flui_platform::SurfaceTarget for WaylandSurface {
    /// The compositor: the window asks for its next frame only once the
    /// frame callback [`pre_present_notify`](flui_platform::SurfaceTarget::pre_present_notify)
    /// arms is answered, or its grace runs out (`frame_hold::HOLD_GRACE`),
    /// whether the window is open or retired.
    fn frame_pacing(&self) -> flui_platform::FramePacing {
        flui_platform::FramePacing::Compositor
    }

    /// Arms the surface's frame callback with the commit the present
    /// makes: the next frame the window delivers waits until the
    /// compositor has taken this one, or the grace after which a present
    /// that never committed is given up (`frame_hold::HOLD_GRACE`). Returns
    /// at once. Where the compositor offers
    /// `wp_presentation`, every present of a frame also asks when its
    /// commit is shown ([`presented`]), with the frame the report will
    /// name; a present that shows no frame asks nothing.
    fn pre_present_notify(
        &self,
        frame: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
        if self.retirement.is_retired() {
            return;
        }
        // The present's commit applies the configure acknowledged for
        // this frame, with the buffer drawn at its size.
        self.record.configure_commit.lock().committed();
        let tells = self.presentation.is_some();
        let commit = (self.record.commits.lock()).on_present(frame, tells, Instant::now());
        if let Some(presented) = &self.presentation {
            presented.reports.presenting(frame);
            if let Some(number) = commit.feedback {
                let _feedback = presented.time.manager.feedback(
                    &self.surface.0,
                    &self.queue,
                    PresentedCommit {
                        to: presented.clone(),
                        record: Arc::clone(&self.record),
                        number,
                    },
                );
            }
        }
        let _callback = self.surface.0.frame(
            &self.queue,
            ArmedCallback {
                record: Arc::clone(&self.record),
                callback: commit.callback,
            },
        );
    }

    /// The refresh is this frame's, and no tick's, from here on.
    fn frame_sent_notify(&self, frame: flui_foundation::FrameStamp) {
        self.record.commits.lock().turns.sent(frame);
    }

    /// What the window's next frame needs is guessed by what this one took.
    fn frame_gpu_time_notify(&self, time: flui_foundation::GpuFrameTime) {
        self.record.commits.lock().turns.gpu(time);
    }

    /// A tick has the refresh that no frame of the window needs.
    fn tick_has_room(&self, interval: Duration) -> bool {
        (self.record.commits.lock()).tick_has_room(Instant::now(), interval)
    }

    fn tick_settled_notify(&self) {
        self.record.commits.lock().turns.tick_settled();
    }

    /// Records the keep and changes nothing else: a keep may come while
    /// the window is still open, and it keeps showing and taking input.
    /// Its close has nothing more to do for it: the close destroys only
    /// the window's role objects (the toplevel and its `xdg_surface`), so
    /// the compositor unmaps the window either way, and the `wl_surface` a
    /// surface is made over goes only with its last holder, which this
    /// target is. The target, leaked, keeps it and the connection its
    /// `wl_display` lives on; a present over the role-less surface shows
    /// nothing. The keep is recorded all the same.
    fn keep_past_close(&self) {
        let _first = self.retirement.keep_past_close();
    }

    /// The window's next frame, and a configure that waits for one, wait no
    /// more for this frame to present.
    fn frames_settled_notify(&self, settled: flui_platform::SettledFrames) {
        if self.retirement.is_retired() {
            return;
        }
        self.record.commits.lock().turns.settled(settled.frame());
    }
}

/// A Wayland window's redraw requester: it marks the frame asked for
/// and wakes the owner thread. It holds the window's record weakly, so a
/// requester a waker keeps never keeps a closed window.
pub(super) struct WaylandRedraw {
    pub(super) record: Weak<ToplevelRecord>,
    pub(super) waker: Weak<LoopWaker>,
    pub(super) retirement: Retirement,
}

impl flui_platform::RedrawRequester for WaylandRedraw {
    fn request_redraw(&self) {
        if self.retirement.is_retired() {
            return;
        }
        if let Some(record) = self.record.upgrade() {
            record.asked.ask();
            if let Some(waker) = self.waker.upgrade() {
                waker.wake();
            }
        }
    }
}
impl Dispatch<WlCallback, ArmedCallback> for WaylandState {
    /// The compositor showed the commit the callback was armed with: that
    /// commit happened, so the feedbacks asked up to it are committed.
    fn event(
        _: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        armed: &ArmedCallback,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            armed.record.callback_done(armed.callback);
        }
    }
}

impl Dispatch<WpPresentationFeedback, PresentedCommit> for WaylandState {
    /// A commit was shown: the frame it carried, at its time on the
    /// compositor's presentation clock rebased onto the event clock by its
    /// distance from a reading of that clock, and with the output's
    /// refresh where it is a cadence. A discarded commit (another replaced
    /// it before a refresh) reports nothing, and neither does a feedback
    /// the window forgot (its present was never confirmed committed, or
    /// its surface was replaced: [`presented::CommitFeedbacks`]); the
    /// compositor destroys the feedback after either event.
    fn event(
        _: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        commit: &PresentedCommit,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let (tv_sec_hi, tv_sec_lo, tv_nsec, refresh) = match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                ..
            } => (tv_sec_hi, tv_sec_lo, tv_nsec, refresh),
            wp_presentation_feedback::Event::Discarded => {
                commit.record.commits.lock().discarded(commit.number);
                return;
            }
            _ => return,
        };
        // A zero refresh, a variable rate, is none, as is one outside a cadence.
        let refresh = Duration::from_nanos(u64::from(refresh));
        let refresh = flui_platform::RefreshPeriod::try_from(refresh).ok();
        let (Some(shown), Some(now)) = (
            presented::shown_at(tv_sec_hi, tv_sec_lo, tv_nsec),
            commit.to.time.clock.now(),
        ) else {
            commit.record.commits.lock().discarded(commit.number);
            return;
        };
        let period = refresh.map(flui_platform::RefreshPeriod::get);
        let began = instant_of(now, shown).unwrap_or_else(Instant::now);
        let Some(frame) = (commit.record.commits.lock()).seen(commit.number, began, period) else {
            return;
        };
        let mut report = flui_platform::FramePresented::new(frame, rebased(now, shown));
        if let Some(refresh) = refresh {
            report = report.refresh(refresh);
        }
        commit.to.reports.report(report);
    }
}
