//! The application's handle on its window (ADR-0237).
//!
//! A [`WindowHandle`] reads the window's published [`WindowState`], asks for
//! changes as [`WindowCommand`]s and observes state changes. It is owner-local
//! and weak: it does not keep the window alive, and once the window closes every
//! call answers closed. The host owns the window through a [`WindowSource`].

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::{FrameLatency, PresentGrant, SwapMode};
use flui_layer::SceneBackground;
use flui_painting::styling::OpaqueColor;

use flui_platform::{
    CloseAsker, SizeConstraints, SubmitError, WindowCommand, WindowControl, WindowExtent,
    WindowFrame, WindowMode, WindowPosition, WindowRevision, WindowState,
};

use crate::observation::{Observation, Phase, Subscription, WeakObservation};

mod fullscreen_hold;
mod menu_bar;
mod native_view;
mod orientation_hold;
mod popup;
mod screen_hold;

pub use fullscreen_hold::FullscreenHold;
use fullscreen_hold::FullscreenHolds;
use menu_bar::MenuBarClaims;
pub use menu_bar::WindowMenuBar;
pub use native_view::WindowNativeView;
use native_view::WindowNativeViews;
pub use orientation_hold::OrientationHold;
use orientation_hold::OrientationHolds;
use popup::Popups;
pub use popup::{PopupPlace, ShowPopupError, WindowPopup};
pub use screen_hold::ScreenHold;
use screen_hold::ScreenHolds;

/// The window has closed, or its host is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the window is closed")]
pub struct WindowClosed;

impl From<WindowClosed> for SubmitError {
    fn from(WindowClosed: WindowClosed) -> Self {
        Self::Closed
    }
}

struct Shared {
    control: Box<dyn WindowControl>,
    closed: Cell<bool>,
    /// The colour the window's frames clear to ([`WindowHandle::set_background`]).
    background: Cell<OpaqueColor>,
    /// Whether the last state published says the window system draws a
    /// backdrop behind the window ([`WindowState::backdrop`]); `None` until a
    /// state is published or the first frame reads the control's.
    backdrop: Cell<Option<bool>>,
    /// What the source runs when the background its frames clear to changes:
    /// the UI runtime's request for a frame.
    on_background_change: RefCell<Option<Rc<dyn Fn()>>>,
    /// A published state changed the backdrop and the hook has not run for
    /// it yet: [`WindowSource::drain`] runs it, after the host's bookkeeping.
    background_owed: Cell<bool>,
    /// What the window's last presented frame was presented with, as its
    /// last frame request reported it (ADR-0462 §3).
    present_grant: Cell<Option<PresentGrant>>,
    /// The swap mode set through [`WindowHandle::set_swap_mode`]; `None`
    /// until set on this window, when it keeps the application's default.
    swap_mode: Cell<Option<SwapMode>>,
    /// The swapchain latency set through [`WindowHandle::set_frame_latency`];
    /// `None` until set on this window, when it keeps the application's
    /// default.
    frame_latency: Cell<Option<FrameLatency>>,
    /// What the source runs when the swap mode or frame latency changes:
    /// the UI runtime's request for a frame.
    on_present_change: RefCell<Option<Rc<dyn Fn()>>>,
    screen: ScreenHolds,
    orientation: OrientationHolds,
    fullscreen: FullscreenHolds,
    popups: Popups,
    menu_bar: MenuBarClaims,
    native_views: WindowNativeViews,
}

impl Shared {
    fn scene_background(&self) -> SceneBackground {
        let backdrop = self.backdrop.get().unwrap_or_else(|| {
            let read = self.control.state().backdrop;
            // A state the control published while it answered is newer than
            // its answer: that one is kept.
            let backdrop = self.backdrop.get().unwrap_or(read);
            self.backdrop.set(Some(backdrop));
            backdrop
        });
        SceneBackground::for_window(self.background.get(), backdrop)
    }

    /// Runs the change hook with no borrow held: it is the runtime's, and may
    /// reach this window again. Every caller has committed the change first,
    /// so a hook that panics leaves the background it asked a frame for.
    fn background_changed(&self) {
        let hook = self.on_background_change.borrow().clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Runs the presentation-setting hook with no borrow held: every caller
    /// has committed the change first, so a hook that panics leaves the new
    /// mode or latency in place.
    fn present_changed(&self) {
        let hook = self.on_present_change.borrow().clone();
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// Weak, owner-local capability for one window.
///
/// Acquire it from `LifecycleContext::window` in `init_state` or
/// `did_change_dependencies`, never in build/layout/paint. Commands are
/// admitted at once against the window's capabilities
/// ([`SubmitError::Admission`]) and applied on the owner's next turn, in the
/// order they were made; their effect shows in the next [`WindowState`].
#[derive(Clone)]
pub struct WindowHandle {
    shared: Weak<Shared>,
    states: WeakObservation<WindowState>,
}

/// Two are equal where they are of the same window.
impl PartialEq for WindowHandle {
    fn eq(&self, other: &Self) -> bool {
        self.shared.ptr_eq(&other.shared)
    }
}

impl std::fmt::Debug for WindowHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowHandle").finish_non_exhaustive()
    }
}

impl WindowHandle {
    fn open(&self) -> Result<Rc<Shared>, WindowClosed> {
        self.shared
            .upgrade()
            .filter(|shared| !shared.closed.get())
            .ok_or(WindowClosed)
    }

    fn submit(&self, command: WindowCommand) -> Result<(), SubmitError> {
        self.open()?.control.submit(command)
    }

    /// Whether the window is still open: `false` once it has closed or its
    /// host is gone, when every other call answers closed.
    ///
    /// Reads nothing of the window, so it is the question to ask where only
    /// that matters: [`state`](Self::state) reads the window's snapshot.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open().is_ok()
    }

    /// The window's last published state, with the
    /// [`capabilities`](WindowState::capabilities) that say which commands it
    /// honours.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn state(&self) -> Result<WindowState, WindowClosed> {
        Ok(self.open()?.control.state())
    }

    /// What the window's last presented frame was presented with: the swap
    /// mode the application asked for, the present mode its surface granted
    /// and whether the swapchain may tear (ADR-0462 §3), so an application
    /// learns when its surface granted less than it asked. `None` before the
    /// window presented a frame, and where its host draws through no swapchain
    /// (the headless host).
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn present_grant(&self) -> Result<Option<PresentGrant>, WindowClosed> {
        Ok(self.open()?.present_grant.get())
    }

    /// Ask this window's swapchain to present in `mode` from its next frame on
    /// (ADR-0462 §1). The engine grants the closest mode the surface offers
    /// and never fails configuration; [`Self::present_grant`] reports what the
    /// next presented frame received.
    ///
    /// A fact of the window's presentation, not a window-system command: it
    /// takes effect on every platform and never reaches the window system.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn set_swap_mode(&self, mode: SwapMode) -> Result<(), WindowClosed> {
        let shared = self.open()?;
        if shared.swap_mode.replace(Some(mode)) != Some(mode) {
            shared.present_changed();
        }
        Ok(())
    }

    /// Ask this window's swapchain for at most `latency` frames in flight from
    /// its next frame on (ADR-0347); the host keeps fewer where the window's
    /// frames need no more (ADR-0514). A backend that does not honour the bound
    /// ignores it.
    ///
    /// A fact of the window's presentation, not a window-system command: it
    /// takes effect on every platform and never reaches the window system.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn set_frame_latency(&self, latency: FrameLatency) -> Result<(), WindowClosed> {
        let shared = self.open()?;
        if shared.frame_latency.replace(Some(latency)) != Some(latency) {
            shared.present_changed();
        }
        Ok(())
    }

    /// Set the title.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window cannot, [`SubmitError::Closed`] once it has closed.
    pub fn set_title(&self, title: impl Into<String>) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetTitle(title.into()))
    }

    /// Show `icon` for the window in its title bar, the taskbar and the window
    /// switcher; `None` gives back the application's own.
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where a
    /// window has no icon of its own
    /// ([`WindowCapabilities::sets_icon`](flui_platform::WindowCapabilities::sets_icon));
    /// otherwise as [`Self::set_title`].
    pub fn set_icon(&self, icon: Option<flui_platform::WindowIcon>) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetIcon(icon))
    }

    /// Point the user at the window without taking the focus, or take the
    /// request back (`None`): the taskbar button flashes, the Dock icon
    /// bounces. It ends as the user comes to the window or the window is
    /// hidden, and a window the user is in asks for nothing
    /// ([`WindowCommand::RequestAttention`]).
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window system has no such mark
    /// ([`WindowCapabilities::requests_attention`](flui_platform::WindowCapabilities::requests_attention));
    /// otherwise as [`Self::set_title`].
    pub fn request_attention(
        &self,
        attention: Option<flui_platform::Attention>,
    ) -> Result<(), SubmitError> {
        self.submit(WindowCommand::RequestAttention(attention))
    }

    /// Keep the window out of screenshots, recordings and shared screens, or
    /// let them have it again.
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window system does not keep it
    /// ([`WindowCapabilities::excludes_from_capture`](flui_platform::WindowCapabilities::excludes_from_capture));
    /// otherwise as [`Self::set_title`].
    pub fn exclude_from_capture(&self, excluded: bool) -> Result<(), SubmitError> {
        self.submit(WindowCommand::ExcludeFromCapture(excluded))
    }

    /// Move the window's outer top-left corner to a point of a display, in
    /// that display's logical pixels from its top-left corner: a position the
    /// window's [`state`](Self::state) published, or one built on a display of
    /// the display snapshot. A display unplugged before the command applies
    /// leaves the window where it is.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn set_position(&self, at: WindowPosition) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetPosition(at))
    }

    /// Resize the window's content area, in logical pixels.
    ///
    /// # Errors
    /// [`InvalidGeometry`](flui_platform::AdmissionError::InvalidGeometry) for
    /// a size that encloses no area; otherwise as [`Self::set_title`].
    pub fn set_size(&self, size: WindowExtent) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetSize(size))
    }

    /// Set the content-size limits.
    ///
    /// # Errors
    /// [`InvalidGeometry`](flui_platform::AdmissionError::InvalidGeometry) for
    /// a bad bound or a minimum above the maximum; otherwise as
    /// [`Self::set_title`].
    pub fn set_constraints(&self, constraints: SizeConstraints) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetConstraints(constraints))
    }

    /// Allow or forbid user resizing.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn set_resizable(&self, on: bool) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetResizable(on))
    }

    /// Frame the window: the system's frame, a title bar the application draws
    /// inside a frame the system keeps, or none.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn set_frame(&self, frame: WindowFrame) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetFrame(frame))
    }

    /// Enter a mode; [`WindowMode::Normal`] restores from any other. A
    /// [`FullscreenHold`] that stands does not set it back.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn set_mode(&self, mode: WindowMode) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetMode(mode))?;
        // A minimized window comes back in the mode it had.
        if mode != WindowMode::Minimized {
            self.open()?.fullscreen.mode_was_set(mode);
        }
        Ok(())
    }

    /// Show the window.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn show(&self) -> Result<(), SubmitError> {
        self.submit(WindowCommand::Show)
    }

    /// Hide the window.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn hide(&self) -> Result<(), SubmitError> {
        self.submit(WindowCommand::Hide)
    }

    /// Bring the window to the front and request focus.
    ///
    /// # Errors
    /// As [`Self::set_title`].
    pub fn activate(&self) -> Result<(), SubmitError> {
        self.submit(WindowCommand::Activate)
    }

    /// Have the window system draw `material` behind the window's content
    /// (ADR-0254 §3).
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window draws no material
    /// ([`WindowCapabilities::material`](flui_platform::WindowCapabilities::material));
    /// otherwise as [`Self::set_title`].
    pub fn set_material(&self, material: flui_platform::WindowMaterial) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetMaterial(material))
    }

    /// Clear the window's frames to `color` where its content draws nothing,
    /// from the next frame on (ADR-0469 §1). While the window system draws a
    /// backdrop behind the window ([`WindowState::backdrop`]) the frames clear
    /// to transparent so the backdrop shows, and `color` is what a surface
    /// that cannot show it clears to instead. White until set.
    ///
    /// A fact of the window's frames, not a command to the window: it takes
    /// effect on every platform. The system bars of a phone draw the icons that are seen on it, until
    /// the content asks for others with an `AnnotatedRegion`.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn set_background(&self, color: OpaqueColor) -> Result<(), WindowClosed> {
        let shared = self.open()?;
        if shared.background.replace(color) != color {
            shared.background_changed();
        }
        Ok(())
    }

    /// Hold the pointer inside the window, hold it in place (its motion then
    /// arrives as `PointerEvent::RawMotion`), or let it go. Only a window
    /// with the keyboard focus takes a grab, and it ends with the focus: the
    /// snapshot's [`cursor_grab`](WindowState::cursor_grab) says what the
    /// window holds.
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window takes no such grab
    /// ([`WindowCapabilities::confines_cursor`](flui_platform::WindowCapabilities::confines_cursor),
    /// [`locks_cursor`](flui_platform::WindowCapabilities::locks_cursor));
    /// letting go is taken everywhere. Otherwise as [`Self::set_title`].
    pub fn set_cursor_grab(&self, grab: flui_platform::CursorGrab) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetCursorGrab(grab))
    }

    /// Keep the window above or below the other windows, or neither.
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window system keeps no such level
    /// ([`WindowCapabilities::keeps_on_top`](flui_platform::WindowCapabilities::keeps_on_top),
    /// [`keeps_on_bottom`](flui_platform::WindowCapabilities::keeps_on_bottom));
    /// the normal level is taken everywhere. Otherwise as [`Self::set_title`].
    pub fn set_level(&self, level: flui_platform::WindowLevel) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetLevel(level))
    }

    /// Resize the content only in steps of `step` while the user drags the
    /// frame; `None` lifts the steps.
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window takes no steps
    /// ([`WindowCapabilities::sets_resize_increments`](flui_platform::WindowCapabilities::sets_resize_increments)),
    /// [`InvalidGeometry`](flui_platform::AdmissionError::InvalidGeometry) for a
    /// step that encloses no area; otherwise as [`Self::set_title`].
    pub fn set_resize_increments(
        &self,
        step: Option<flui_platform::WindowExtent>,
    ) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetResizeIncrements(step))
    }

    /// Keep the content at `ratio` while the user drags the frame; `None`
    /// lifts it.
    ///
    /// # Errors
    /// [`Unsupported`](flui_platform::AdmissionError::Unsupported) where the
    /// window keeps no proportion
    /// ([`WindowCapabilities::sets_aspect_ratio`](flui_platform::WindowCapabilities::sets_aspect_ratio));
    /// otherwise as [`Self::set_title`].
    pub fn set_aspect_ratio(
        &self,
        ratio: Option<flui_platform::AspectRatio>,
    ) -> Result<(), SubmitError> {
        self.submit(WindowCommand::SetAspectRatio(ratio))
    }

    /// Ask the window to close through the vetoed close path; the window may
    /// stay open. Asking is not closing: the window's close guard and then
    /// the application's close-request handler decide, on the owner's next
    /// turn, as for a close for [`CloseReason::Owner`](crate::CloseReason::Owner).
    /// A refusal is recorded as that close (a
    /// [`PendingClose`](crate::PendingClose) whose `discard_and_close` closes
    /// the window), never as an answer to a quit.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn request_close(&self) -> Result<(), WindowClosed> {
        self.open()?.control.request_close(CloseAsker::Owner);
        Ok(())
    }

    /// Ask the window to close as the user, through the same vetoed close path
    /// as [`request_close`](Self::request_close): the window's close guard and
    /// the application's close-request handler see
    /// [`CloseReason::User`](crate::CloseReason::User), as for the title bar's
    /// own button. For a control the user pressed, such as a drawn close
    /// button; code that closes the window on its own account uses
    /// [`request_close`](Self::request_close). A guard's holds refuse a user's
    /// close only where the window system asks before it closes a window (a
    /// desktop); on a phone and in a browser only the close-request handler
    /// decides, as for any user's close there.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn request_user_close(&self) -> Result<(), WindowClosed> {
        self.open()?.control.request_close(CloseAsker::User);
        Ok(())
    }

    /// Register for future state changes and return the state now. The
    /// callback is never invoked synchronously by this method; it runs in FIFO
    /// order on the owner's turn after a new state is published, a reentrant
    /// publish queues behind the active walk, and a callback panic is held until
    /// every eligible callback has run. Retain the returned token.
    ///
    /// # Errors
    /// [`WindowClosed`] once the window has closed.
    pub fn subscribe(
        &self,
        callback: impl FnMut(&WindowState) + 'static,
    ) -> Result<(WindowState, WindowSubscription), WindowClosed> {
        // Registered first, read second: a state published while the snapshot
        // is read is delivered to the new subscriber instead of falling between
        // an old snapshot and a registration that came too late.
        let (_, token) = self
            .states
            .subscribe(Box::new(callback))
            .map_err(|_| WindowClosed)?;
        let state = self.open()?.control.state();
        Ok((state, WindowSubscription { _token: token }))
    }
}

/// Cancels a window-state callback on drop. Does not retain the window or the
/// callback.
#[must_use = "dropping the subscription cancels window observation"]
pub struct WindowSubscription {
    _token: Subscription<WindowState>,
}

impl std::fmt::Debug for WindowSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowSubscription").finish_non_exhaustive()
    }
}

/// Composition-root owner of one window's [`WindowHandle`]s.
///
/// The host publishes each new [`WindowState`] with [`Self::publish`] and
/// delivers it with [`Self::drain`], outside any lock; it closes the source
/// before the window's terminal notification.
///
/// It also holds what the window's frames clear to ([`Self::scene_background`]):
/// the colour the application set, a fact of the frames that the window system
/// never sees, so it stays out of `flui-platform`'s [`WindowControl`], which
/// names no painting type, and the backdrop the published states report.
/// Every runner that builds a source carries both with no code of its own
/// (ADR-0469 §1).
#[doc(hidden)]
pub struct WindowSource {
    shared: Rc<Shared>,
    states: Observation<WindowState>,
    /// The revision subscribers last received.
    published: Cell<Option<WindowRevision>>,
}

impl std::fmt::Debug for WindowSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowSource").finish_non_exhaustive()
    }
}

impl WindowSource {
    /// A source whose handles reach the window through `control`.
    #[must_use]
    pub fn new(control: impl WindowControl + 'static) -> Self {
        Self {
            shared: Rc::new(Shared {
                control: Box::new(control),
                closed: Cell::new(false),
                background: Cell::new(OpaqueColor::WHITE),
                backdrop: Cell::new(None),
                on_background_change: RefCell::new(None),
                background_owed: Cell::new(false),
                present_grant: Cell::new(None),
                swap_mode: Cell::new(None),
                frame_latency: Cell::new(None),
                on_present_change: RefCell::new(None),
                screen: ScreenHolds::default(),
                orientation: OrientationHolds::default(),
                fullscreen: FullscreenHolds::default(),
                popups: Popups::default(),
                menu_bar: MenuBarClaims::default(),
                native_views: WindowNativeViews::default(),
            }),
            states: Observation::transient(),
            published: Cell::new(None),
        }
    }

    /// A weak handle for the window's content.
    #[must_use]
    pub fn handle(&self) -> WindowHandle {
        WindowHandle {
            shared: Rc::downgrade(&self.shared),
            states: self.states.downgrade(),
        }
    }

    /// Queue a newly published state for the subscribers. A closed source
    /// ignores it. A state whose [`backdrop`](WindowState::backdrop) differs
    /// from the last one known changes the
    /// [scene background](Self::scene_background), and the next
    /// [`drain`](Self::drain) runs the change hook; before one is known no
    /// frame has read it, so none is redrawn. Runs no code it does not own.
    pub fn publish(&self, state: WindowState) {
        let seen = self.shared.backdrop.replace(Some(state.backdrop));
        if seen.is_some_and(|seen| seen != state.backdrop) {
            self.shared.background_owed.set(true);
        }
        self.shared.screen.published(state.is_seen());
        self.shared.fullscreen.published(state.mode);
        self.shared.popups.published(&state);
        let _ = self.states.commit(state, Phase::Open, |_| true);
    }

    /// Publish the window's current state, unless subscribers already have its
    /// revision, and deliver it. For the host to call when the window reports
    /// that its state may have changed; the report carries no payload, so a
    /// repeated report costs nothing.
    pub fn publish_current(&self) {
        if self.queue_current().is_some() {
            self.drain();
        }
    }

    /// Queue the window's current state for the subscribers when its revision
    /// is new, without delivering it, and return that state. A host that acts
    /// on the new state itself does so before calling [`Self::drain`], so the
    /// subscribers' code runs after the host's own bookkeeping.
    pub fn queue_current(&self) -> Option<WindowState> {
        let state = self.shared.control.state();
        if self.published.replace(Some(state.revision)) == Some(state.revision) {
            return None;
        }
        self.publish(state.clone());
        Some(state)
    }

    /// What the window's frames clear to: transparent over the window's colour
    /// while the window system draws a backdrop behind it, as the last published
    /// state reports or, before one is, the control answers; else the colour.
    #[must_use]
    pub fn scene_background(&self) -> SceneBackground {
        self.shared.scene_background()
    }

    /// Hold `grant`, what the window's last presented frame was presented
    /// with, for its handles' [`WindowHandle::present_grant`]. Runs no code it
    /// does not own.
    pub fn note_present_grant(&self, grant: PresentGrant) {
        self.shared.present_grant.set(Some(grant));
    }

    /// The swap mode last set through [`WindowHandle::set_swap_mode`], or
    /// `None` if this window still uses the application's default.
    #[must_use]
    pub fn swap_mode(&self) -> Option<SwapMode> {
        self.shared.swap_mode.get()
    }

    /// The frame latency last set through [`WindowHandle::set_frame_latency`],
    /// or `None` if this window still uses the application's default.
    #[must_use]
    pub fn frame_latency(&self) -> Option<FrameLatency> {
        self.shared.frame_latency.get()
    }

    /// Run `hook` whenever [`Self::swap_mode`] or [`Self::frame_latency`]
    /// changes through a handle. Runs with no borrow of the source held, and
    /// replaces any hook set before.
    pub fn on_present_change(&self, hook: impl Fn() + 'static) {
        let replaced = self.shared.on_present_change.replace(Some(Rc::new(hook)));
        drop(replaced);
    }

    /// Run `hook` whenever [`Self::scene_background`] changes: the colour set
    /// through a handle, or the backdrop a published state reports. It runs
    /// with no borrow of the source held, so it may read the source again; it
    /// replaces the hook set before.
    pub fn on_background_change(&self, hook: impl Fn() + 'static) {
        let replaced = self
            .shared
            .on_background_change
            .replace(Some(Rc::new(hook)));
        drop(replaced);
    }

    /// Run the change hook a published backdrop owes, ask the window about its
    /// screen where it came into sight or went out of it
    /// ([`WindowHandle::keep_screen_on`]), then deliver queued states in FIFO
    /// order. Nested drains defer to the active walk; the first panic, the
    /// hook's included, resumes after every eligible callback ran. A closed
    /// source runs no hook.
    pub fn drain(&self) {
        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| self.shared.follow_screen());
        first.contain(|| self.shared.follow_fullscreen());
        self.shared.take_displaced_popups(&mut first);
        if self.shared.background_owed.replace(false) && !self.shared.closed.get() {
            first.contain(|| self.shared.background_changed());
        }
        first.absorb(self.states.drain());
        first.resume();
    }

    /// Close the window's handles: later calls answer closed and every
    /// subscription and what hears of a popup, a native view or the menu bar is released.
    /// Idempotent.
    pub fn close(&self) {
        self.shared.closed.set(true);
        self.states.begin_close();
        self.states.request_finish();
        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| self.drain());
        self.shared.popups.release(&mut first);
        self.shared.menu_bar.release(&mut first);
        self.shared.native_views.release(&mut first);
        first.resume();
    }
}

impl Drop for WindowSource {
    fn drop(&mut self) {
        // A drop raises no release failure: `first` discards it when it drops.
        let mut first = flui_foundation::panic::FirstPanic::new();
        self.states.release(&mut first);
        self.shared.popups.release(&mut first);
        self.shared.menu_bar.release(&mut first);
        self.shared.native_views.release(&mut first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static_assertions::assert_not_impl_any!(WindowHandle: Send, Sync);
    static_assertions::assert_not_impl_any!(WindowSubscription: Send, Sync);
}
