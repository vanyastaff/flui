//! What the raster thread draws into (ADR-0254 §5).
//!
//! A [`PlatformWindow`](crate::PlatformWindow) stays on its owner thread. The
//! thread that presents frames gets a [`SurfaceTarget`] from
//! [`PlatformWindow::surface_target`](crate::PlatformWindow::surface_target)
//! instead: the window's raw handles and the pre-present notification, and
//! nothing else of the window.

use std::time::Duration;

use flui_foundation::{FrameStamp, GpuFrameTime};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use super::layers::SurfaceLayers;
use super::swap_chain::NewSwapChain;
use crate::native_view::{NativeViewLayer, NativeViewsOfFrame};

/// The surface of one window, as the thread that presents its frames holds
/// it.
///
/// It is `Send + Sync + 'static` so a renderer can hold it, wherever it runs,
/// for as long as it keeps a GPU surface, and it implements the two
/// `raw-window-handle` traits wgpu's safe surface creation reads.
///
/// # Where a surface is made
///
/// Holding a target is free on any thread; making a surface from it is not.
/// The Apple targets hand out their view on the main thread only and the
/// Android target its native window on the looper thread only, and answer
/// [`HandleError::Unavailable`](raw_window_handle::HandleError::Unavailable) elsewhere: a renderer creates and recreates
/// its surface there (on Apple, `raw-window-metal` makes the Metal layer on
/// the main thread alone). Win32, the web and headless answer on any
/// thread.
///
/// # Once the window is gone
///
/// A target does not keep its window open. The Apple targets keep the
/// window's content view alive until the renderer lets go of the target; the
/// others hold no reference to the window. Once the native window is
/// destroyed (closed, or recycled by the OS) or its surface is gone, both
/// handle queries answer [`HandleError::Unavailable`](raw_window_handle::HandleError::Unavailable), and keep answering it:
/// a renderer that re-queries the target on recovery never receives a handle
/// for a window that no longer exists. The handle a query returned before
/// stays the caller's to stop using; the window's handler is told first,
/// through [`SurfaceChange::Release`](crate::SurfaceChange::Release), on every
/// host whose surface can go away while the window lives.
///
/// How each host knows its window is gone: every host marks the window
/// retired where it retires its native window (its delivery's retirement),
/// and beyond that
///
/// - **Win32**: the window's identity probe (its class and the address of its
///   context), so a destroyed `HWND`, or one the OS recycled for another
///   window, answers `Unavailable`;
/// - **AppKit and UIKit**: the window's closed flag, set when the window
///   closes or its last handle drops; UIKit also answers `Unavailable` for a
///   window detached from its scene;
/// - **Android**: while the activity has no native window (after
///   `TerminateWindow`); a pause that keeps the window keeps the target;
/// - **X11, Wayland and the web**: the retirement alone;
/// - **headless**: always, since no native window exists.
pub trait SurfaceTarget: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static {
    /// A frame is about to be presented into this surface.
    ///
    /// The thread that presents calls it once per presented frame,
    /// immediately before the present. On Wayland it arms the surface's frame
    /// callback, so the next redraw the window asks for waits for the
    /// compositor: one per display refresh while the surface is visible, none
    /// while it is hidden, and asks the compositor when the frame is shown. A
    /// host whose window system has no such protocol returns at once, and says
    /// so where it implements this.
    ///
    /// `frame` is the stamp of the frame this present shows, `None` for a
    /// present that shows no frame of the window (a scene lent outside its
    /// frames). A host whose window reports presentation carries it with the
    /// present to the platform's answer for that present, and the report
    /// names it ([`FramePresented::frame`](crate::FramePresented::frame)); a
    /// present without a frame is never reported. A host whose window reports
    /// none ignores it.
    ///
    /// `statistics` is what the presenter read from its swap chain about the
    /// frames it presented before this one, for a host whose platform reports
    /// presentation there and nowhere the host can reach on its own (DXGI on
    /// Windows), or names a shown present by its number alone (X11): the host
    /// turns it into the window's
    /// [`FrameRequest::presented`](crate::FrameRequest::presented). A presenter
    /// that reads nothing passes [`SwapChainStatistics::None`].
    fn pre_present_notify(&self, frame: Option<FrameStamp>, statistics: SwapChainStatistics);

    /// A frame is about to be seen, by its present or by its layer's
    /// ([`SurfaceLayers::show`]): called on the thread that presents, once it has
    /// nothing else to do for the frame but that. `finish` waits until the GPU has
    /// drawn it, for a tenth of a second at the longest.
    ///
    /// Win32 has no word for a window's size and its content together. While the
    /// user drags an edge its host has the frame of the next size drawn before the
    /// window takes that size, and here it calls `finish` and waits until both fall
    /// between the same two compositions of the desktop (ADR-0523 §2). Every other
    /// host, and Win32 outside a drag, returns at once, the default. A target that
    /// wraps another passes it on.
    fn before_shown(&self, _finish: &dyn Fn()) {}

    /// The surface has another swap chain, about to make its first present, or
    /// none. With a chain it is called by the thread that presents, right before
    /// that present's [`pre_present_notify`](Self::pre_present_notify), after every
    /// configure of the surface, and also as soon as a configure changed how many
    /// presents the chain holds, which another may change again before a present;
    /// with `None` as the surface is given up or its device lost, when nothing of
    /// the chain before is waited for any more.
    ///
    /// A host that starts a window's frame by what its swap chain holds
    /// (ADR-0514) counts the chain's presents from here (ADR-0495): X11 against the
    /// presents the server completes, Win32 against the signal the chain itself
    /// gives. A host that waits for something else (Wayland's frame callback, a
    /// display link, the browser's animation frame) ignores it, the default. A
    /// target that wraps another passes it on, or the frames of the wrapped
    /// window start over a full chain.
    fn swap_chain_notify(&self, _chain: Option<NewSwapChain>) {}

    /// The layers this window is composed of, for a presenter whose swap chains
    /// go on layers and not on the window itself (ADR-0500). Called on the thread
    /// that presents, once for each surface it is given, after the layers of the
    /// surface before are dropped.
    ///
    /// Win32 answers with `DirectComposition`'s. `None`, the default, where the
    /// swap chain is made on the window: the window system then keeps what the
    /// window showed until the chain's first present (Wayland, X11), or a chain
    /// changes its size without a new one (Metal, the browser). A target that
    /// wraps another passes it on.
    fn layers(&self) -> Option<Box<dyn SurfaceLayers>> {
        None
    }

    /// What the window does with the native views it holds; `None`, the default, while it holds
    /// none and on a host that never does (ADR-0577 §3). The thread that presents asks before
    /// each frame it draws, and has the surface carry alpha as long as the answer is `Some`.
    /// A target that wraps another passes it on.
    fn native_view_layer(&self) -> Option<NativeViewLayer> {
        None
    }

    /// The native views of the frame that is about to be drawn, told by the thread that presents
    /// before it takes the frame's swap chain image, only while
    /// [`native_view_layer`](Self::native_view_layer) answers `Some`.
    ///
    /// The host moves nothing yet unless it can do so in one step with the present:
    /// [`native_views_settled`](Self::native_views_settled) follows, once for each call of this. A
    /// target that wraps another passes both on.
    fn native_views_of_frame(&self, _frame: NativeViewsOfFrame<'_>) {}

    /// The frame [`native_views_of_frame`](Self::native_views_of_frame) told of was `presented`:
    /// its views stand where it said from now on. Otherwise it is not seen, and they stay where the
    /// frame before had them. Called on the same thread, right after the present, and after
    /// [`SurfaceLayers::show`] where the present made a layer seen.
    fn native_views_settled(&self, _presented: bool) {}

    /// `frame` of the window is on its way to a present another thread makes:
    /// the app runner calls it on the window's thread, right before it hands
    /// the frame to a raster thread, and holds its own state meanwhile, so the
    /// host returns at once and calls nothing back. A
    /// [`pre_present_notify`](Self::pre_present_notify) of it or of a later frame
    /// ends it, and so does a
    /// [`frames_settled_notify`](Self::frames_settled_notify) of it. A frame
    /// drawn on the window's thread presents before its wake returns and is
    /// not told.
    ///
    /// A host that starts a frame by what its swap chain holds counts
    /// the frames on their way: each keeps the room it started with, or the
    /// next would start with the same (ADR-0495). A host that counts none
    /// ignores it, the default. A target that wraps another passes it on.
    fn frame_sent_notify(&self, _frame: FrameStamp) {}

    /// A frame of the window, if it was on its way to a present, ends without one,
    /// or none of them is on its way. Called from any thread: by the renderer, on
    /// the thread that renders, for a frame the window drew that it ends without
    /// presenting (never for a tick of an animation it draws alone), before the
    /// settlement that wakes the window; and by the app runner, on the window's
    /// thread, for a frame that another took the place of while it waited for a
    /// raster thread, and with [`SettledFrames::All`] after a wake that leaves no
    /// frame of the window on one.
    ///
    /// On Wayland, where one frame at most is under way, a configure waits for
    /// it to present before the frame drawn at its size starts; this ends the
    /// wait for a frame that will not present. On Win32 and X11 one frame fewer
    /// keeps room in the swap chain ([`frame_sent_notify`](Self::frame_sent_notify)),
    /// and an X11 window tells its window manager that it drew a size once a frame
    /// of that size is seen, or changed nothing.
    /// A host that waits on no frame ignores it, the default.
    fn frames_settled_notify(&self, _settled: SettledFrames) {}

    /// How long the GPU took for a frame of the window that presented. The app runner tells
    /// it on the window's thread as the window builds a later frame, in the order of the
    /// frames, those left out that no device timed. It holds its own state meanwhile, so
    /// the host returns at once and calls nothing back.
    ///
    /// A host that starts a frame as late as the ones before it allow (Win32, X11) learns
    /// from it how long those took (ADR-0514). A host that does not ignores it, the
    /// default. A target that wraps another passes it on.
    fn frame_gpu_time_notify(&self, _time: GpuFrameTime) {}

    /// Whether the renderer may draw a tick now: a scene the window sent before,
    /// drawn again for an animation in it, one every `interval`, with no frame of
    /// the window's (ADR-0439 §3). A raster thread asks before each tick, but for
    /// the one an animation ends in. A tick refused is asked for again a few times
    /// until the next one is due, since the window's frame may turn out to have nothing
    /// to draw.
    ///
    /// On Win32 and Wayland a tick would otherwise take the room in the swap chain, or the
    /// commit, that the window's next frame waits for, at every refresh. `true`, the default, where
    /// no frame of the window waits for what a tick takes. A target that wraps
    /// another passes it on.
    fn tick_has_room(&self, _interval: Duration) -> bool {
        true
    }

    /// The tick that [had room](Self::tick_has_room) ends without a present, so a
    /// host that kept the room for it has it back. One that presents ends with its
    /// [`pre_present_notify`](Self::pre_present_notify), which names the frame the
    /// tick draws again. Called on the thread that renders. A target that wraps
    /// another passes it on.
    fn tick_settled_notify(&self) {}

    /// Who decides when this surface's frames are shown: a fact of the host,
    /// fixed for the life of the target, which a renderer reads once when it
    /// makes the surface and keeps for every reconfiguration (ADR-0356).
    ///
    /// [`FramePacing::Compositor`] where [`pre_present_notify`](Self::pre_present_notify)
    /// arms a frame callback and the window asks for no frame until the
    /// compositor answers it (Wayland): such a surface presents without
    /// waiting on the compositor itself. Every other host's surface is paced
    /// by its display, the default.
    fn frame_pacing(&self) -> FramePacing {
        FramePacing::Display
    }
    /// A raster thread that did not answer may still present over a surface
    /// made from this target, so the native window it names must outlive the
    /// close (ADR-0305 §9).
    ///
    /// Called on the owner thread once the raster thread is known wedged (it
    /// did not answer a detach or an attach), for every window it served:
    /// usually while the window is open,
    /// or during its close for a window whose detach found the thread wedged.
    /// A later call does nothing. A keep on an open window only records it:
    /// the window keeps showing and taking input. Its close (by the
    /// user, a command or the application's exit) then hides the
    /// native window instead of destroying it and keeps what its handles
    /// name. The window is closed to the application as any closed window
    /// is: its handler is released, it is in no window list, it takes no
    /// input, and the handle queries answer
    /// [`HandleError::Unavailable`](raw_window_handle::HandleError::Unavailable).
    /// A host whose native window is already destroyed (by its own close
    /// before the keep, the OS or another client), or whose surface names no
    /// native window (the web), does nothing, and says so where it implements
    /// this.
    fn keep_past_close(&self);
}

/// Who decides when a surface's frames are shown, which decides how a
/// renderer presents on it ([`SurfaceTarget::frame_pacing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FramePacing {
    /// The display: the swap chain gives room for a present as the display takes
    /// one, and a host that hears of it starts no frame before (ADR-0495).
    #[default]
    Display,
    /// The compositor: the host withholds the next frame until the frame
    /// callback its present carried is answered.
    Compositor,
}

/// The platform's connection to its window system, which the one GPU instance
/// of an application is made on (ADR-0305 §2).
///
/// wgpu reads an instance's display when the instance is made and again at
/// every surface it makes, and refuses a surface whose display differs. A
/// window's [`SurfaceTarget`] cannot be that display: once its window closes
/// it answers [`HandleError::Unavailable`](raw_window_handle::HandleError::Unavailable),
/// and the next window's surface would then find no display. The host hands
/// out its own connection instead, which lives as long as anything holds it:
///
/// - **Wayland**: the connection the host's windows are made on, and **X11**: one that only
///   the graphics driver reads. Each answers the same display handle as every target of the
///   host;
/// - **Win32**, **AppKit**, **UIKit**, **Android** and **the web**: their
///   display handle, which carries no pointer;
/// - **headless**: no display; it answers
///   [`HandleError::NotSupported`](raw_window_handle::HandleError::NotSupported),
///   and an instance made over it makes no window surface.
///
/// A connection that answered a handle once answers the same one for as long
/// as it is held, on any thread. Not implemented for a window's target, so
/// passing one where the connection belongs does not compile.
pub trait DisplayConnection: HasDisplayHandle + Send + Sync + 'static {
    /// Whether the host waits for a window's swap chain before it starts a frame, by
    /// the signal the chain gives as it has room for a present
    /// ([`NewSwapChain::room`], ADR-0495).
    ///
    /// The presenter then never waits for that signal itself, which takes room
    /// each time it is waited for, and hands it to the host. With `false`, the
    /// default, the presenter waits for room as it takes the chain's next
    /// image. Read when a surface's instance is made, and the same for as long as
    /// the connection is held.
    fn waits_for_room(&self) -> bool {
        false
    }
}

/// Which frames of a window are on no way to a present any more
/// ([`SurfaceTarget::frames_settled_notify`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettledFrames {
    /// This one, which changed nothing: the window shows already what it drew.
    Unchanged(FrameStamp),
    /// This one, which was not drawn or not shown: it failed, its window was covered or
    /// hidden, its surface was another, or a later frame took its place. What it was to
    /// show is still to come.
    Undrawn(FrameStamp),
    /// Every one: none of the window's frames is on its way.
    All,
}

impl SettledFrames {
    /// The one frame it is about, where it is about one.
    #[must_use]
    pub const fn frame(self) -> Option<FrameStamp> {
        match self {
            Self::Unchanged(frame) | Self::Undrawn(frame) => Some(frame),
            Self::All => None,
        }
    }
}

/// What a presenter read from its swap chain before a present: the platform's
/// own record of when its earlier frames reached the screen, in the platform's
/// units, which the window's host rebases onto the event timeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SwapChainStatistics {
    /// The presenter read nothing.
    #[default]
    None,
    /// How many presents the swap chain made before this one, as the presenter
    /// counted them, for a system that tells nothing of the kind: the present
    /// about to be made is number `made + 1` of its swap chain, and a count
    /// lower than the one before is a new swap chain. The X server names a
    /// shown present by that number (its Present extension).
    Presents(u64),
    /// A DXGI swap chain's counters.
    Dxgi(DxgiStatistics),
}

/// What a presenter read from a DXGI swap chain before a present: how many
/// presents the swap chain made before this one, and what its frame
/// statistics name shown.
///
/// The two share one numbering, the swap chain's presents counted from its
/// creation: the present about to be made is number
/// [`last_present_count`](Self::last_present_count) + 1, and a shown present's
/// [`present_count`](DxgiFrameStatistics::present_count) is the number it was
/// made with. So the host keeps the frame of each numbered present and reports
/// a shown present as the frame it carried. A count lower than the one before
/// is a new swap chain, whose numbers name none of the old one's presents.
///
/// ```
/// use flui_platform::{DxgiFrameStatistics, DxgiShown, DxgiStatistics};
///
/// let read = DxgiStatistics::new(41, DxgiShown::Present(DxgiFrameStatistics::new(39, 1_201, 9_000_000)));
/// assert_eq!(read.last_present_count, 41);
/// assert!(matches!(read.shown, DxgiShown::Present(shown) if shown.present_count == 39));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DxgiStatistics {
    /// `GetLastPresentCount`: how many presents the swap chain made before the
    /// one about to be.
    pub last_present_count: u32,
    /// What `GetFrameStatistics` answered.
    pub shown: DxgiShown,
}

impl DxgiStatistics {
    /// The counters a presenter read, field by field in declaration order.
    #[must_use]
    pub const fn new(last_present_count: u32, shown: DxgiShown) -> Self {
        Self {
            last_present_count,
            shown,
        }
    }
}

/// What a DXGI swap chain's `GetFrameStatistics` answered before a present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DxgiShown {
    /// No statistics: nothing shown yet, or the read failed.
    Nothing,
    /// The newest present the display showed.
    Present(DxgiFrameStatistics),
    /// The statistics broke off (`DXGI_ERROR_FRAME_STATISTICS_DISJOINT`: a
    /// mode change, a move to another output): the next statistics do not
    /// compare with the earlier ones.
    Disjoint,
}

/// A DXGI swap chain's frame statistics, as `IDXGISwapChain::GetFrameStatistics`
/// fills `DXGI_FRAME_STATISTICS`, read before a present.
///
/// The statistics name the newest present the display has shown:
/// [`present_count`](Self::present_count) is that present's number, and it was
/// shown at the refresh [`sync_refresh_count`](Self::sync_refresh_count), which
/// began at [`sync_qpc_time`](Self::sync_qpc_time) on the performance counter.
/// A host reports a present once: a read naming the present or the refresh it
/// last reported is a repeat.
///
/// ```
/// use flui_platform::DxgiFrameStatistics;
///
/// let read = DxgiFrameStatistics::new(40, 1_201, 9_000_000);
/// assert_eq!(read.present_count, 40);
/// assert_eq!(read.sync_qpc_time, 9_000_000);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DxgiFrameStatistics {
    /// `PresentCount`: the number of the newest present the display showed.
    pub present_count: u32,
    /// `SyncRefreshCount`: the refresh at which it was shown.
    pub sync_refresh_count: u32,
    /// `SyncQPCTime`: when that refresh began, in `QueryPerformanceCounter`
    /// ticks.
    pub sync_qpc_time: i64,
}

impl DxgiFrameStatistics {
    /// The statistics a presenter read, field by field in declaration order.
    #[must_use]
    pub const fn new(present_count: u32, sync_refresh_count: u32, sync_qpc_time: i64) -> Self {
        Self {
            present_count,
            sync_refresh_count,
            sync_qpc_time,
        }
    }
}

/// Asks one window for a frame from any thread (ADR-0254 §5).
///
/// [`PlatformWindow::request_redraw`](crate::PlatformWindow::request_redraw)
/// is the owner thread's, like every method of the window. A thread that is
/// not the owner — an async task's waker, a signal written on a worker, an
/// accessibility adapter's thread — asks through the requester the window
/// handed out instead. It never blocks: the host carries the request to the
/// owner where its window system needs that (AppKit), and asks the window
/// system directly where any thread may (Win32, Android). Once the
/// window is gone, a request reaches nothing.
///
/// Any `Fn() + Send + Sync + 'static` closure is a requester, which is what a
/// window built outside the hosts hands out.
pub trait RedrawRequester: Send + Sync + 'static {
    /// Ask the window for a frame, as
    /// [`request_redraw`](crate::PlatformWindow::request_redraw) does on the
    /// owner thread.
    fn request_redraw(&self);
}

impl<F: Fn() + Send + Sync + 'static> RedrawRequester for F {
    fn request_redraw(&self) {
        self();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// What a renderer takes: an owned raw-handle source it may keep on any
    /// thread. `Arc<dyn SurfaceTarget>` is one on its own, with no other crate
    /// in the graph enabling `raw-window-handle/alloc`.
    const fn assert_bounds<T: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static>() {}
    const _: () = assert_bounds::<Arc<dyn SurfaceTarget>>();
}
