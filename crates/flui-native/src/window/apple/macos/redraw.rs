//! When an AppKit window is asked for a frame, and when that frame starts.
//!
//! Any thread asks ([`MacOSRedraw`]). The frame starts once the window's Metal layer has room
//! for the present it ends with, and as late before its refresh as the window's frames allow
//! (ADR-0514): until then the window's owner lane holds it back
//! ([`MacOSWindow::start_asked_frame`]), and looks again as Metal shows a frame and as its time
//! comes. It then runs in the display pass that `setNeedsDisplay:` brings, reads the input
//! that arrived in the meantime, and nothing in it waits for the display.

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use flui_platform::{PlatformWindow, RedrawRequester};
use objc2_app_kit::NSApplication;
use web_time::Instant;

use super::{MacOSWindow, MainWeakWindow};
use crate::owner::apple::layer_frames::LayerFrames;
use crate::owner::apple::macos::content_view;
use crate::owner::apple::macos::display_pass;
use crate::owner::apple::macos::{LaneTimer, WeakWakePump, exec_async_on_owner, on_owner_thread};
use crate::owner::apple::timed_frame::{ArmedTick, TimedTick};
use crate::owner::frame_hold::FrameHold;

/// How long a redraw request waits that no turn of the owner lane can send, since a loop
/// inside a display pass runs them all ([`defer_redraw`]). Such a loop lasts for as long as a
/// menu or a panel is open, and a request put off to its next turn each time would spin it.
const NESTED_LOOP_LOOKS: Duration = Duration::from_millis(50);

/// Choose which arm a redraw request takes on the owner thread: the
/// display-pass deferral, or the inline send, and start it.
///
/// Free-standing so an always-run test can pin the *choice* without an
/// NSWindow, which a bare test process cannot construct. Both arms arrive as
/// closures, so what a test observes is exactly which one started; what the
/// window's own `request_redraw` supplies for them is pinned by the bundled
/// frame-pump probe, which reads frames rather than closures.
///
/// AppKit discards a `setNeedsDisplay:` issued while it is displaying the view,
/// and the frame a display pass runs asks for its next frame from exactly there
/// (`updateLayer` → frame request → scheduler wake): that one request is dropped
/// and the pump stops for good: no frame, no wake, no frame. See
/// `display_pass` for the measurement behind that. The same call one turn
/// of the owner lane later is honoured instead, because the pass has unwound by
/// then; this is ADR-0039 §4(c) realised on AppKit: a wake that arrives while
/// the drain gate is closed defers rather than draining.
///
/// A request from any other moment is already outside the pass (a request from
/// another thread reaches the owner on a lane turn of its own), so it stays
/// inline rather than paying a turn. The marker's grain is the thread, not this
/// window's pass, so a request for another window issued while any view on this
/// thread is displaying also defers: conservative, and one lane turn late at
/// worst, never dropped.
fn dispatch_redraw_request(defer: impl FnOnce(), send_inline: impl FnOnce()) {
    if display_pass::in_display_pass() {
        defer();
        return;
    }
    send_inline();
}

impl MacOSWindow {
    /// Ask AppKit to display this window's content view.
    ///
    /// The one place `setNeedsDisplay:` is sent: a request outside a display
    /// pass sends it at once, and a deferred one a turn of the owner lane
    /// later. `deferred` records which of the two sent it, because the two are
    /// only distinguishable in a log by their timing otherwise, and telling
    /// "the frame re-armed itself and the pump continued" from "the frame
    /// re-armed itself and was discarded" is what this whole path exists to
    /// make observable.
    ///
    /// Main thread only, which the window being neither `Send` nor `Sync` proves.
    fn set_needs_display(&self, deferred: bool) {
        // The frame this asks for carries the display's current refresh: a
        // rate change since the last frame is a new snapshot revision.
        self.sync_layer_refresh();
        self.view.setNeedsDisplay(true);
        // AppKit owns the display pass that turns this into a
        // call of `updateLayer`; nothing in this backend can observe it, so the
        // two ends of the pump are instrumented separately: this line
        // (the request went out) and the content view's `update_layer` (AppKit
        // asked for content). A request with no matching `updateLayer` is
        // otherwise invisible from here, so when a trace subscriber is
        // attached, report the AppKit state the display pass is gated
        // on. The reads are messages, so they are behind the level
        // check rather than unconditional fields.
        if tracing::enabled!(tracing::Level::TRACE) {
            let app = NSApplication::sharedApplication(self.main);
            let view_frame = self.view.frame();
            tracing::trace!(
                window_visible = self.ns_window.isVisible(),
                occlusion = self.ns_window.occlusionState().0,
                needs_display = self.view.needsDisplay(),
                view_in_window = self.view.window().is_some(),
                is_key = self.ns_window.isKeyWindow(),
                app_active = app.isActive(),
                policy = app.activationPolicy().0,
                window_number = self.ns_window.windowNumber(),
                on_active_space = self.ns_window.isOnActiveSpace(),
                has_screen = self.ns_window.screen().is_some(),
                alpha = self.ns_window.alphaValue(),
                level = self.ns_window.level(),
                view_hidden = self.view.isHiddenOrHasHiddenAncestor(),
                vx = view_frame.origin.x,
                vy = view_frame.origin.y,
                vw = view_frame.size.width,
                vh = view_frame.size.height,
                backing_scale = self.ns_window.backingScaleFactor(),
                deferred,
                "request_redraw: setNeedsDisplay sent to content view"
            );
        }
    }

    /// Ask AppKit for a frame of this window now, on its owner thread: inline,
    /// or a lane turn later from inside a display pass
    /// ([`dispatch_redraw_request`]). `handle` is this window's weak handle,
    /// which the deferred turn finds it through.
    fn redraw_on_owner(&self, handle: &Arc<MainWeakWindow>) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        dispatch_redraw_request(
            // The deferral runs a lane turn later, after this call has
            // returned, so it carries the window's weak handle rather than a
            // borrow of it.
            || {
                defer_redraw(
                    crate::owner::apple::macos::owner_queue(),
                    Arc::clone(handle),
                );
            },
            || self.start_asked_frame(false),
        );
    }

    /// Start the frame this window was asked for, if one is and may start now; else the
    /// window looks again when it may, or sooner, as Metal shows a frame of it
    /// ([`LayerFrames::wake_by`]). Outside a display pass, on the owner thread.
    fn start_asked_frame(&self, deferred: bool) {
        let now = Instant::now();
        let Some(hold) = content_view::frame_hold(&self.view, now) else {
            return;
        };
        if let FrameHold::Until(starts) = hold {
            let wait = starts.saturating_duration_since(now);
            self.redraw().frame_starts.set(wait);
        } else {
            self.set_needs_display(deferred);
        }
    }
}

/// Defer a redraw request to the next turn of the owner lane, delivering it
/// there if that turn lands outside AppKit's display pass.
///
/// The caller is inside AppKit's display pass of this window's view, where
/// `setNeedsDisplay:` is discarded; this hands the same call to the lane so
/// it lands after the pass has unwound instead of during it. This is
/// ADR-0039 §4(c) realised on AppKit: the frame transaction is a region the
/// drain gate is closed for, and a wake arriving while it is closed defers
/// rather than draining. Hence asynchronous, and never blocking: a display
/// pass runs on the owner thread, so a synchronous hop would run the body
/// inline, during the pass, the exact call AppKit discards.
///
/// The turn reaches the window through its weak handle, which upgrades on the
/// owner thread alone and keeps no window alive: a window dropped before the
/// turn runs is not found, and one that closed meanwhile is found but not
/// messaged: the request has nothing left to redraw.
///
/// A request that finds itself in a pass again waits for [`NESTED_LOOP_LOOKS`].
fn defer_redraw(owner: &'static dispatch2::DispatchQueue, window: Arc<MainWeakWindow>) {
    exec_async_on_owner(owner, move || {
        // The handle upgrades on the window's owner thread alone, which this
        // turn runs on, under the lane guard `exec_async_on_owner` installed.
        let Some(window) =
            (window.upgrade()).filter(|window| !window.closed.load(Ordering::SeqCst))
        else {
            tracing::trace!(
                "request_redraw: window closed before the deferred request ran; request dropped"
            );
            return;
        };
        // This turn is supposed to run after the pass has unwound, and that is
        // what a lane turn normally is: the run loop services the lane at its
        // top level, after AppKit's display pass has returned. The premise is
        // only as strong as the drain, though. A display pass that opens a
        // nested run loop (a modal panel, a drag session, a menu track)
        // services this same lane from *inside* itself, so a turn can land in
        // a pass after all, and messaging AppKit from there would discard the
        // request again, silently: a discarded deferral leaves the same trace
        // as a working one. So the turn checks rather than trusting the timing.
        // The window still holds the request, and looks again until the pass
        // has ended.
        if display_pass::in_display_pass() {
            tracing::trace!(
                "request_redraw: the deferred turn landed inside another display pass (a \
                 nested run loop is draining the owner lane); the window looks again later"
            );
            window.redraw().frame_starts.set(NESTED_LOOP_LOOKS);
            return;
        }
        window.start_asked_frame(true);
    });
}

/// Run `window`'s armed `tick` for the timed frame it was asked for, on its
/// owner lane after `delay`: the live tick, served, asks the window for a
/// frame, and early, runs again for the rest; a superseded one does nothing
/// ([`TimedFrame::tick`]). A window closed or gone by then has nothing to
/// draw.
pub(super) fn schedule_timed_frame(
    owner: &'static dispatch2::DispatchQueue,
    window: Arc<MainWeakWindow>,
    tick: ArmedTick,
    delay: std::time::Duration,
) {
    crate::owner::apple::macos::exec_after_on_owner(owner, delay, move || {
        let Some(owned) = window.upgrade() else {
            return;
        };
        if owned.closed.load(Ordering::SeqCst) {
            return;
        }
        let ran = owned
            .timed_frame
            .borrow_mut()
            .tick(tick, flui_platform::EventTime::now());
        match ran {
            TimedTick::Serve => PlatformWindow::request_redraw(&*owned),
            TimedTick::Wait(rest) => schedule_timed_frame(owner, window, tick, rest),
            TimedTick::Stale => {}
        }
    });
}

/// A macOS window's redraw requester (ADR-0254 §5): what asks the window for a
/// frame from any thread.
///
/// It holds the window's weak handle, which upgrades on the owner thread
/// alone, so it keeps no window alive and reaches nothing once the window is
/// gone. A request first arms the platform's wake pump, from whichever thread
/// asks: a frame arms its fallback deadline while it runs, and the pump is what
/// looks back at that deadline once the frame has gone (see
/// `owner::apple::macos::wake_pump`). Then the window looks at once whether the
/// frame may start, on the owner thread; from any other thread that is queued
/// on the owner lane, without waiting, since AppKit's views are the main
/// thread's alone.
pub(super) struct MacOSRedraw {
    /// The window, on its owner thread while it lives.
    window: Arc<MainWeakWindow>,
    /// The window's owner lane.
    owner: &'static dispatch2::DispatchQueue,
    /// Whether `owner` is the main queue.
    owner_is_main: bool,
    /// The window's frames, which are asked for here.
    frames: Arc<LayerFrames>,
    /// Has the window look again as the frame it holds back is to start.
    frame_starts: LaneTimer,
    /// The platform's wake pump. `Weak`, and a `OnceLock`: the pump is
    /// platform-owned and outlives every window, so a requester must not keep
    /// it alive, and the slot is filled once, by the window position's
    /// `open` right after construction. A window constructed without a
    /// platform leaves it empty and never arms one.
    wake_pump: OnceLock<WeakWakePump>,
}

impl MacOSRedraw {
    /// The requester of `window`, whose lane is `owner` and whose frames are `frames`: they
    /// have it look again, as its timer does.
    pub(super) fn new(
        window: MainWeakWindow,
        owner: &'static dispatch2::DispatchQueue,
        owner_is_main: bool,
        frames: Arc<LayerFrames>,
    ) -> Self {
        let window = Arc::new(window);
        let shown = Arc::clone(&window);
        frames.wake_by(Box::new(move || {
            let window = Arc::clone(&shown);
            exec_async_on_owner(owner, move || look_again(&window));
        }));
        let due = Arc::clone(&window);
        Self {
            window,
            owner,
            owner_is_main,
            frames,
            frame_starts: LaneTimer::new(owner, move || look_again(&due)),
            wake_pump: OnceLock::new(),
        }
    }

    /// The window, for a task on its owner lane.
    pub(super) fn window(&self) -> Arc<MainWeakWindow> {
        Arc::clone(&self.window)
    }

    /// The window's owner lane.
    pub(super) fn owner(&self) -> &'static dispatch2::DispatchQueue {
        self.owner
    }

    /// Hand the requester the platform's wake pump, which it keeps for good.
    pub(super) fn install_wake_pump(&self, pump: WeakWakePump) {
        // The slot is read on every redraw, from any thread, so a window never
        // changes pumps: a second install is ignored.
        let _ = self.wake_pump.set(pump);
    }
}

/// `window` looks whether the frame it was asked for may start, on its owner thread.
fn look_again(window: &Arc<MainWeakWindow>) {
    if let Some(owned) = window.upgrade() {
        owned.redraw_on_owner(window);
    }
}

impl RedrawRequester for MacOSRedraw {
    fn request_redraw(&self) {
        self.frames.asked.ask();
        // A frame is coming, so the wake pump should look at the deadline that
        // frame is about to arm. Before the frame is asked for, not after: a
        // deferred request is a lane turn away, and the pump needs to be
        // scheduled no later than the frame itself.
        if let Some(pump) = self.wake_pump.get().and_then(std::sync::Weak::upgrade) {
            pump.arm();
        }
        if on_owner_thread(self.owner, self.owner_is_main) {
            look_again(&self.window);
            return;
        }
        let window = Arc::clone(&self.window);
        exec_async_on_owner(self.owner, move || look_again(&window));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    /// Always-run, AppKit-free pin on the display-pass decision: a redraw
    /// request issued while this thread is inside a display pass must take the
    /// deferral arm and must NOT send inline. The inline `setNeedsDisplay:` is
    /// precisely the call AppKit discards mid-pass, and the reason the pump used
    /// to stop after one frame, so this is the branch that carries the fix, and
    /// deleting it must fail here.
    ///
    /// Both arms arrive as closures, so both are observable without an NSWindow
    /// (a bare test process cannot construct one). The `DisplayPassGuard` is the
    /// real marker the production decision reads, entered on this thread the way
    /// `view.rs`'s `draw_rect` enters it around a dispatched frame.
    #[test]
    fn a_redraw_request_inside_a_display_pass_defers_and_never_sends_inline() {
        let deferred = Arc::new(AtomicBool::new(false));
        let inline = Arc::new(AtomicBool::new(false));
        let (deferred_flag, inline_flag) = (Arc::clone(&deferred), Arc::clone(&inline));

        {
            let _pass = display_pass::DisplayPassGuard::enter();
            dispatch_redraw_request(
                || deferred_flag.store(true, Ordering::SeqCst),
                move || inline_flag.store(true, Ordering::SeqCst),
            );
        }

        assert!(
            deferred.load(Ordering::SeqCst),
            "a request from inside a display pass must defer: the inline call is the one AppKit \
             discards during the pass, and the frame it belonged to has already gone"
        );
        assert!(
            !inline.load(Ordering::SeqCst),
            "the inline arm must not run inside a display pass: it is the stalled-pump bug"
        );
    }
}
