//! What a host reports when it asks for a frame, and what it learned about the frames it showed.

use flui_foundation::{FrameStamp, PresentGrant};

use crate::{EventTime, RefreshPeriod};

/// A request for one frame, on the event timeline of [`EventTime`].
///
/// A backend fills what its platform reports and nothing it would have to invent (ADR-0254):
/// [`vsync`](Self::vsync) is the platform's frame timestamp rebased onto the event epoch, or the
/// backend's own reading of that clock when the request was admitted where the platform reports
/// none, and [`target_present`](Self::target_present) is `None` unless the platform names when
/// this frame will be shown. A host that chose when the frame starts (ADR-0514) names both: the
/// refresh it chose the start for, which the frame is seen at if it is done in time, and one so
/// many refreshes before it as for the frame before, so an animation moves on by as much as the
/// display does however late in its refresh each frame starts. A host that shows each frame for
/// several refreshes, on a machine that saves energy (ADR-0518), says for how long:
/// [`interval`](Self::interval), or [`track_interval`](Self::track_interval) alone with a frame
/// that keeps to no refresh. [`presented`](Self::presented) is the
/// platform's newest report, since the window's last request, of an earlier frame shown, naming
/// that frame (ADR-0347), so a request and the input before it are measured on one timeline.
///
/// # Examples
///
/// ```
/// use flui_foundation::{
///     FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
/// };
/// use flui_platform::{EventTime, FramePresented, FrameRequest, RefreshPeriod};
///
/// let vsync = EventTime::from_nanos(16_000_000);
/// let shown = EventTime::from_nanos(33_000_000);
/// let request = FrameRequest::new(vsync).target_present(shown);
/// assert_eq!(request.vsync, vsync);
/// assert_eq!(request.target_present, Some(shown));
/// assert_eq!(FrameRequest::new(vsync).target_present, None);
///
/// let each_second = RefreshPeriod::from_hz(72.0).expect("a cadence");
/// assert_eq!(FrameRequest::new(vsync).interval(each_second).interval, Some(each_second));
/// let at_once = FrameRequest::new(vsync).track_interval(each_second);
/// assert_eq!((at_once.interval, at_once.track_interval), (None, Some(each_second)));
/// assert!(!FrameRequest::new(vsync).content_lost);
/// assert!(FrameRequest::new(vsync).content_lost().content_lost);
/// assert!(!FrameRequest::new(vsync).resize_step);
/// assert!(FrameRequest::new(vsync).resize_step().resize_step);
///
/// let address = PresentationAddress {
///     ui_runtime_id: UiRuntimeId::new(1),
///     presentation_id: PresentationId::new(1),
/// };
/// let frame = FrameStamp::new(address, FrameEpoch::ZERO.next(), SurfaceGeneration::ZERO.next());
/// let earlier = FramePresented::new(frame, EventTime::from_nanos(9_000_000));
/// let request = FrameRequest::new(vsync).presented(earlier);
/// assert_eq!(request.presented, Some(earlier));
///
/// use flui_foundation::{PresentGrant, PresentedMode, SwapMode};
/// let grant = PresentGrant::new(SwapMode::Newest, PresentedMode::Fifo, false);
/// assert_eq!(FrameRequest::new(vsync).present_grant(grant).present_grant, Some(grant));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameRequest {
    /// When the frame's vsync happened: the time its animations show.
    pub vsync: EventTime,
    /// When the frame will be shown if it is done in time, where the platform says so or the host
    /// chose its start for a refresh.
    pub target_present: Option<EventTime>,
    /// The time from this frame to the next of an animation, where the host shows a frame for
    /// more than a refresh. `None` is a frame at each refresh, or a host that does not decide
    /// it. What counts the time between two frames of the window goes by it.
    pub interval: Option<RefreshPeriod>,
    /// The time from one draw of the window's motion tracks to the next (ADR-0439 §3), where
    /// that is not the time between its frames. The renderer draws the tracks by itself, so on a
    /// machine that saves energy they keep to its pace also while the window's frames keep to
    /// none, as those under a menu. `None` is as the frames.
    pub track_interval: Option<RefreshPeriod>,
    /// The platform's newest report, since the window's last request, of an earlier frame shown,
    /// if it made one. A window whose capabilities say it reports no presentation
    /// ([`WindowCapabilities::reports_presentation`](crate::WindowCapabilities::reports_presentation))
    /// never fills it.
    pub presented: Option<FramePresented>,
    /// Whether the platform discarded what the window showed since the window's last frame: an
    /// X11 `Expose` of a window no compositing manager redirects (the server keeps no copy of a
    /// window's pixels, so a window mapped, or uncovered by another, shows what lay there
    /// before). The UI runtime publishes its retained scene with full damage, so the raster side
    /// draws and presents the whole window though nothing in the tree changed, and so does every
    /// later frame until one is shown. No layer is painted or recorded again. A platform whose
    /// compositor keeps the window's last frame never sets it. The application's host sets it too,
    /// for a window whose snapshot waits for a frame that leaves an image (ADR-0472 §2).
    pub content_lost: bool,
    /// The present mode the window's last presented frame was presented with, and the mode the
    /// application asked for (ADR-0462 §3). The application's host fills it from the settlement
    /// of the window's frames, and the UI runtime hands it to the window's handle, where the
    /// application reads it (`WindowHandle::present_grant`); `None` before the window presented
    /// a frame, and where the host's renderer holds no surface.
    pub present_grant: Option<PresentGrant>,
    /// Whether the user's drag stands still until this call returns: a step of a Win32 live
    /// resize. The window takes the size the frame is drawn for right after, or has it already, and
    /// the desktop shows it with what the window presented last. So a handler whose frames
    /// another thread draws answers once this one is presented, or the content falls behind the
    /// window's edge; it bounds that wait (ADR-0523 §3). A host whose
    /// compositor waits for the content itself (Wayland's configure, X11's
    /// `_NET_WM_SYNC_REQUEST`) never sets it.
    pub resize_step: bool,
}

impl FrameRequest {
    /// A request whose vsync is `vsync` and whose present time is unknown.
    #[must_use]
    pub const fn new(vsync: EventTime) -> Self {
        Self {
            vsync,
            target_present: None,
            interval: None,
            track_interval: None,
            presented: None,
            content_lost: false,
            present_grant: None,
            resize_step: false,
        }
    }

    /// The same request carrying `grant`, what the window's last presented frame was presented
    /// with.
    #[must_use]
    pub const fn present_grant(mut self, grant: PresentGrant) -> Self {
        self.present_grant = Some(grant);
        self
    }

    /// The same request with the time its frame is to be shown at.
    #[must_use]
    pub const fn target_present(mut self, target_present: EventTime) -> Self {
        self.target_present = Some(target_present);
        self
    }

    /// The same request, of a window whose frames follow one another by `interval`.
    #[must_use]
    pub const fn interval(mut self, interval: RefreshPeriod) -> Self {
        self.interval = Some(interval);
        self
    }

    /// The same request, of a window whose motion tracks are drawn every `interval`, whatever
    /// the time between its frames is.
    #[must_use]
    pub const fn track_interval(mut self, interval: RefreshPeriod) -> Self {
        self.track_interval = Some(interval);
        self
    }

    /// The same request carrying the platform's report of an earlier frame shown.
    #[must_use]
    pub const fn presented(mut self, presented: FramePresented) -> Self {
        self.presented = Some(presented);
        self
    }

    /// The same request, asking for a frame that draws the whole window because the platform
    /// discarded what it showed.
    #[must_use]
    pub const fn content_lost(mut self) -> Self {
        self.content_lost = true;
        self
    }

    /// The same request, of a window whose drag stands still until the request returns.
    #[must_use]
    pub const fn resize_step(mut self) -> Self {
        self.resize_step = true;
        self
    }
}

impl From<EventTime> for FrameRequest {
    /// A request that knows only its vsync.
    fn from(vsync: EventTime) -> Self {
        Self::new(vsync)
    }
}

/// The platform's report that a frame presented into a window reached the screen.
///
/// [`frame`](Self::frame) names the frame the report describes: the stamp the raster side handed
/// the window's surface target with that frame's present
/// ([`SurfaceTarget::pre_present_notify`](crate::SurfaceTarget::pre_present_notify)), which the
/// host carried to the platform's answer for that present (a DXGI or Present number, the feedback of
/// a Wayland commit, a Metal drawable's handler). A report is never matched to a frame by when it
/// arrived: with two or three presents in flight, or a present the display dropped, the frame shown
/// is not the newest one presented, so a host that cannot tell which present was shown reports
/// nothing. A present that shows no frame of the window (a scene lent outside its frames) is never
/// reported.
///
/// [`at`](Self::at) is the instant the display started showing the frame (the refresh it was
/// latched for), as the operating system measured it, rebased onto the event epoch: it compares
/// with an input event's [`EventTime`] without conversion, so the time from an input to the frame
/// that showed its effect is a subtraction. It is never a prediction: a platform that only names
/// when a frame will be shown fills [`FrameRequest::target_present`] instead. A window whose
/// [`reports_presentation`](crate::WindowCapabilities::reports_presentation) is `Emulated` names the
/// refresh its frame was handed to a compositor at, which shows it at its next pass (X11 under a
/// compositing manager).
///
/// # Examples
///
/// ```
/// use core::time::Duration;
/// use flui_foundation::{
///     FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
/// };
/// use flui_platform::{EventTime, FramePresented, RefreshPeriod};
///
/// let address = PresentationAddress {
///     ui_runtime_id: UiRuntimeId::new(1),
///     presentation_id: PresentationId::new(1),
/// };
/// let frame = FrameStamp::new(address, FrameEpoch::ZERO.next(), SurfaceGeneration::ZERO.next());
/// let tap = EventTime::from_nanos(1_000_000);
/// let period = RefreshPeriod::try_from(Duration::from_micros(16_667)).expect("60 Hz");
/// let shown = FramePresented::new(frame, EventTime::from_nanos(25_000_000)).refresh(period);
/// assert_eq!(shown.frame, frame);
/// assert_eq!(shown.at.saturating_duration_since(tap), Duration::from_millis(24));
/// assert_eq!(shown.refresh, Some(period));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FramePresented {
    /// The frame shown: the stamp its present carried.
    pub frame: FrameStamp,
    /// When the display started showing the frame.
    pub at: EventTime,
    /// The display's refresh period when it showed the frame, where the platform reports a fixed
    /// one that is a cadence; `None` for a variable or unknown rate.
    pub refresh: Option<RefreshPeriod>,
}

impl FramePresented {
    /// Frame `frame` shown at `at`, at an unknown refresh rate.
    #[must_use]
    pub const fn new(frame: FrameStamp, at: EventTime) -> Self {
        Self {
            frame,
            at,
            refresh: None,
        }
    }

    /// The same report with the display's refresh period.
    #[must_use]
    pub const fn refresh(mut self, refresh: RefreshPeriod) -> Self {
        self.refresh = Some(refresh);
        self
    }
}
