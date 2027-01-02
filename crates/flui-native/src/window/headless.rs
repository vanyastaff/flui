//! The headless window: [`HeadlessHostWindow`], the native window every
//! [`HeadlessPlatform`](crate::testing::HeadlessPlatform) opens, its system chrome
//! ([`HeadlessSystemChrome`]), what the headless "operating system" refuses or
//! clamps ([`HeadlessWindowPolicy`]), so a test can see a window snapshot
//! report the outcome rather than the request, and [`HeadlessWindows`], the
//! windows the platform tracks.

use std::{
    cell::RefCell,
    rc::{Rc, Weak as RcWeak},
    sync::{Arc, Weak},
    thread,
};

use cursor_icon::CursorIcon;
use flui_foundation::PopupId;
use flui_foundation::geometry::{Bounds, Point, Size, device_size, snap};
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::input::regions::{DeviceInputRegion, InputRegion};
use flui_platform::menu::{MenuBarEvent, MenuBarPicture, MenuEntryId};
use flui_platform::popup::{
    PopupArea, PopupDismissal, PopupEvent, PopupShow, PopupSurface, PopupSurfaceChange, ShownPopups,
};
use flui_platform::text::store::TextStoreHost;
use flui_platform::{
    AdmittedCommand, ApplyError, Brightness, Cursor, CursorError, CursorGrab, DispatchEventResult,
    DisplayDescription, DisplayId, NormalGeometry, PlatformInput, PlatformTextInput,
    PlatformWindow, SizeConstraints, SurfaceChange, Unsupported, UnsupportedReason,
    WindowCapabilities, WindowCommand, WindowFocus, WindowFrame, WindowGeometry, WindowHandler,
    WindowId, WindowIdMint, WindowInteraction, WindowLevel, WindowMaterial, WindowMode,
    WindowOptions, WindowPosition, WindowState, haptics::PlatformHaptics,
};

use crate::host::{self, ScreenBounds, WindowFacets, WindowPositions};
use crate::host_window::HostWindow;
use crate::input::regions::ProjectedInputRegions;
use crate::owner::OpenWindowError;

use crate::owner::OpenWindows;
use crate::owner::headless::SimulatedDisplays;
use crate::owner::headless::TextStoreHostFactory;
use crate::owner::headless::{
    HeadlessLoop, HeadlessState, HeldPresses, TrackedWindows, consult_exit_policy,
};
use crate::owner::window_delivery::{Publication, WindowDelivery};
use crate::text::WindowTextInput;
use crate::window::state::{ReportedFacts, Sample, SampledGeometry, WindowStateCell};
use crate::window::work_areas::work_areas;
#[cfg(feature = "scripted")]
use crate::{host::Host, platform::HostPlatform};

/// What the headless host imposes on its windows.
///
/// A window command is a request (ADR-0237): the host may clamp a size or
/// decline a mode, and the window's snapshot shows what happened. The default
/// limits impose nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct HeadlessWindowPolicy {
    /// The largest window the host allows, in logical pixels. A larger
    /// resize request ends at this size.
    pub max_window_size: Option<Size<f64>>,
    /// Whether the host declines to maximize a window: the maximize request
    /// is accepted and the window stays as it was.
    pub refuses_maximize: bool,
}

#[cfg(feature = "scripted")]
impl HeadlessWindowPolicy {
    /// Cap windows at `size`.
    #[must_use]
    pub const fn with_max_window_size(mut self, size: Size<f64>) -> Self {
        self.max_window_size = Some(size);
        self
    }

    /// Make the host decline to maximize windows.
    #[must_use]
    pub const fn refusing_maximize(mut self) -> Self {
        self.refuses_maximize = true;
        self
    }
}

/// The ids of the headless windows of every
/// [`HeadlessPlatform`](crate::testing::HeadlessPlatform) in the process.
///
/// A headless test builds several independent platforms whose windows later
/// meet in one application registry, which keys them by id: a mint per
/// platform would give the first window of each the same id. One mint for the
/// process issues each id once, never 0, and refuses the open with
/// [`OpenWindowError::IdsExhausted`] once it has issued them all.
static HEADLESS_WINDOW_IDS: CrossThreadMutex<WindowIdMint> =
    CrossThreadMutex::new(WindowIdMint::new());

/// The windows the headless platform tracks, and what the simulated OS gives
/// every window opened from now on.
///
/// The host builds it and hands it to the loop, which holds it as
/// [`TrackedWindows`]; each window keeps it to leave it when it closes.
/// Public where it is defined, as the host's table names it, and nameable only
/// inside the crate.
pub struct HeadlessWindows {
    desktop: RefCell<HeadlessDesktop>,
    /// The windows deferred opens built, kept on the owner thread until they
    /// close, as a native host keeps the windows it opened: what the opener
    /// gets is their identity.
    deferred: RefCell<rustc_hash::FxHashMap<WindowId, Rc<dyn HostWindow>>>,
    /// What every window hands out of the window-level positions.
    positions: WindowPositions<()>,
}

impl std::fmt::Debug for HeadlessWindows {
    // `try_borrow`: formatting while the same thread borrows the set mutably
    // would otherwise panic.

    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("HeadlessWindows");
        match self.desktop.try_borrow() {
            Ok(desktop) => out.field("windows", &desktop.windows.len()),
            Err(_) => out.field("windows", &format_args!("<borrowed>")),
        };
        out.finish_non_exhaustive()
    }
}

struct HeadlessDesktop {
    /// The open windows, in the order they opened: the last is topmost.
    windows: Vec<HeadlessHostWindow>,
    /// Whether the windows sit on one desktop and answer
    /// [`PlatformWindow::window_at`] ([`HeadlessPlatform::with_window_placement`](crate::testing::HeadlessPlatform::with_window_placement)).
    placement: bool,
    /// What every window opened from now on honours
    /// ([`HeadlessPlatform::with_window_capabilities`](crate::testing::HeadlessPlatform::with_window_capabilities)).
    capabilities: WindowCapabilities,
    /// What the host clamps or declines for every window opened from now on
    /// ([`HeadlessPlatform::with_window_policy`](crate::testing::HeadlessPlatform::with_window_policy)).
    policy: HeadlessWindowPolicy,
    /// Whether every window opened from now on is given its frames at the screen's refreshes
    /// ([`HeadlessPlatform::with_paced_frames`](crate::testing::HeadlessPlatform::with_paced_frames)).
    paced: bool,
}

/// Everything a window of this host can do but having the system's menu bar.
fn without_a_menu_bar() -> WindowCapabilities {
    let mut parts = WindowCapabilities::ALL.into_parts();
    parts.menu_bar = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    without_native_views(parts.into_capabilities())
}

/// `capabilities` without the system's views inside the window, whatever a caller asked for: this
/// host has nothing to place under a frame. The headless window of `flui-testing` plays them.
fn without_native_views(capabilities: WindowCapabilities) -> WindowCapabilities {
    if !capabilities.native_views().is_available() {
        return capabilities;
    }
    let mut parts = capabilities.into_parts();
    parts.native_views = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    parts.into_capabilities()
}

impl HeadlessWindows {
    /// No window yet; each one opened hands out `positions`.
    pub(crate) fn new(positions: WindowPositions<()>) -> Self {
        Self {
            deferred: RefCell::new(rustc_hash::FxHashMap::default()),
            desktop: RefCell::new(HeadlessDesktop {
                windows: Vec::new(),
                placement: false,
                capabilities: without_a_menu_bar(),
                policy: HeadlessWindowPolicy::default(),
                paced: false,
            }),
            positions,
        }
    }

    /// Stops tracking window `id`.
    fn forget(&self, id: WindowId) {
        crate::owner::headless::unregister_window_frames(id);
        self.desktop
            .borrow_mut()
            .windows
            .retain(|window| window.id != id);
        let deferred = self.deferred.borrow_mut().remove(&id);
        crate::owner::call_point::retire(deferred);
    }
}

impl OpenWindows for HeadlessWindows {
    fn is_empty(&self) -> bool {
        self.desktop.borrow_mut().windows.is_empty()
    }
}

impl TrackedWindows for HeadlessWindows {
    /// Builds a fresh headless window under an already-locked `state`, threading
    /// it through the same register/activate bookkeeping for the synchronous
    /// `Platform::open_window` and the deferred-open resolution
    /// ([`HeadlessDeferredWindowOpens::resolve_next`](crate::testing::HeadlessDeferredWindowOpens::resolve_next)),
    /// so the two stay byte-for-byte consistent.
    fn open(
        self: Rc<Self>,
        state: &mut HeadlessState,
        platform: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
        options: WindowOptions,
        handler: &mut Option<Rc<dyn WindowHandler>>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        // Refused before an id or `handler` is taken, so a rejected open drops
        // the caller's handler outside `HeadlessState`'s borrow.
        let opening = options.geometry()?;
        let window_id = HEADLESS_WINDOW_IDS.lock().next()?;
        let handler = handler.take().expect("handler present once admitted");
        let (capabilities, limits, paced, placement, owner) = {
            let desktop = self.desktop.borrow_mut();
            let owner = options.owner.filter(|owner_id| {
                desktop
                    .windows
                    .iter()
                    .any(|w| w.id() == *owner_id && !w.state.borrow().closed)
            });
            (
                desktop.capabilities,
                desktop.policy,
                desktop.paced,
                desktop.placement,
                owner,
            )
        };
        // The window opens where its options place it, on a display the
        // system holds; otherwise at the corner of the primary display, as a
        // window system places a window it was given no place for.
        let placed = opening
            .position
            .filter(|_| capabilities.places_at_open().is_available())
            .and_then(|at| Some((state.display(at.display())?, at.at())));
        let (display, position) = match placed {
            Some((display, at)) => (Some(display), at),
            None => (
                state.window_display().and_then(|id| state.display(id)),
                Point::new(0.0, 0.0),
            ),
        };
        let mut window = HeadlessHostWindow::new(
            window_id,
            options,
            platform,
            Rc::downgrade(&self),
            HeadlessWindowSetup {
                positions: self.positions,
                text_store_host: state.text_store_host.clone(),
                display,
                position,
                capabilities,
                limits,
                paced,
                screen: placement.then(|| Arc::clone(&state.displays)),
                opening,
                owner,
            },
            WindowDelivery::new(handler, state.input_availability),
        );

        window
            .delivery
            .read_devices_through(window.platform_state.clone(), |state| {
                state.borrow().devices.present()
            });
        window.drag = state.window_drag_source(Arc::clone(&window.held));
        if let (Some(signal), Some(turn)) =
            (state.owner_signal.upgrade(), state.owner_turn.upgrade())
        {
            window.delivery.resume_through_signal(&signal, &turn);
            if placement {
                // A display change moves the work areas around the window.
                let delivery = Rc::downgrade(&window.delivery);
                let reread =
                    crate::owner::signal::OwnerSignal::owner_wake(&signal, &turn, move || {
                        if let Some(delivery) = delivery.upgrade() {
                            delivery.publish_state();
                        }
                    });
                state.displays.lock().windows.push((window_id, reread));
            }
            let frames = Rc::downgrade(&window.frames);
            window.redraw.owner = Some(OwnerRedraw {
                signal: Arc::downgrade(&signal),
                wake: crate::owner::signal::OwnerSignal::owner_wake(&signal, &turn, move || {
                    if let Some(frames) = frames.upgrade() {
                        frames.request();
                    }
                }),
            });
        }
        state.notices.mark_stale_on_wake(&window.window_state);

        self.desktop.borrow_mut().windows.push(window.clone());

        Ok(Rc::new(window) as Rc<dyn HostWindow>)
    }

    /// The deferred open's window stays with the host until it closes.
    fn keep_deferred(&self, window: &Rc<dyn HostWindow>) {
        self.deferred
            .borrow_mut()
            .insert(window.id(), Rc::clone(window));
    }

    fn deliveries_of_all(&self) -> Vec<Rc<WindowDelivery>> {
        self.desktop
            .borrow_mut()
            .windows
            .iter()
            .map(|window| Rc::clone(&window.delivery))
            .collect()
    }

    fn delivery_of(&self, id: WindowId) -> Option<Rc<WindowDelivery>> {
        self.desktop
            .borrow_mut()
            .windows
            .iter()
            .find(|window| window.id == id)
            .map(|window| Rc::clone(&window.delivery))
    }
}

/// The headless windows' test controls: builders taken before
/// [`Platform::run`](crate::Platform::run) consumes the platform.
#[cfg(feature = "scripted")]
impl<H: Host<Loop = HeadlessLoop, Window = HeadlessHostWindow>> HostPlatform<H> {
    /// Place this backend's windows on one desktop, as Win32 and AppKit place
    /// theirs: each window's content starts at the position its published
    /// [`WindowState`] reports (this host draws no frame; a window opens where
    /// its options place it or at the desktop origin, and
    /// [`HeadlessHostWindow::simulate_move`], a move command or a mode change moves
    /// it), the window opened last is topmost, and [`PlatformWindow::window_at`] answers from
    /// that layout. Without it `window_at` answers
    /// [`WindowAt::Unknown`](flui_platform::WindowAt::Unknown), as on Wayland.
    #[must_use]
    pub fn with_window_placement(self) -> Self {
        self.window_shared().desktop.borrow_mut().placement = true;
        self
    }

    /// Make every window this platform opens from now on honour exactly
    /// `capabilities`, to test a caller against a host that cannot do
    /// everything. The default is [`WindowCapabilities::ALL`] but for a menu bar
    /// of the system, so that an application's menus stand in the window, where
    /// whoever drives it finds them. Native views are the one thing no window of
    /// this host has, whatever `capabilities` say. A command whose
    /// capability is `false` is refused as unsupported and changes nothing.
    #[must_use]
    pub fn with_window_capabilities(self, capabilities: WindowCapabilities) -> Self {
        self.window_shared().desktop.borrow_mut().capabilities = without_native_views(capabilities);
        self
    }

    /// Make the host clamp or decline what windows opened from now on ask
    /// for, to test that a snapshot reports the outcome and not the request.
    /// The default imposes nothing.
    #[must_use]
    pub fn with_window_policy(self, limits: HeadlessWindowPolicy) -> Self {
        self.window_shared().desktop.borrow_mut().policy = limits;
        self
    }

    /// Give every window opened from now on its frames at the screen's refreshes, as a display
    /// paces them: a window that asks for a frame has it at the next
    /// [`HeadlessOpenWindows::refresh`], one at each however often it asked. Without it a frame
    /// is given as it is asked for, so a window that asks for the next one from each, an animated
    /// one, runs as many frames as an owner turn has room for.
    #[must_use]
    pub fn with_paced_frames(self) -> Self {
        self.window_shared().desktop.borrow_mut().paced = true;
        self
    }

    /// The windows this platform holds open, through a handle that outlives
    /// [`Platform::run`](crate::Platform::run): a test reaches a window the
    /// application opened, to close it as the user would, without a way into
    /// the application's handler.
    #[must_use]
    pub fn open_windows(&self) -> HeadlessOpenWindows {
        HeadlessOpenWindows {
            windows: Rc::downgrade(self.window_shared()),
        }
    }
}

/// The windows a headless platform holds open
/// ([`HeadlessPlatform::open_windows`](crate::testing::HeadlessPlatform::open_windows)).
/// Empty once the platform is gone.
#[derive(Clone, Debug)]
#[cfg(feature = "scripted")]
pub struct HeadlessOpenWindows {
    windows: RcWeak<HeadlessWindows>,
}

#[cfg(feature = "scripted")]
impl HeadlessOpenWindows {
    /// Every open window, in the order it opened: the last is topmost.
    #[must_use]
    pub fn all(&self) -> Vec<HeadlessHostWindow> {
        self.windows
            .upgrade()
            .map_or_default(|windows| windows.desktop.borrow_mut().windows.clone())
    }

    /// The screen refreshes at `vsync`, the time the frames show: each window that asked for a
    /// frame since the last refresh is given one, in the order they opened. Of a platform with
    /// [paced frames](crate::testing::HeadlessPlatform::with_paced_frames); of any other it does
    /// nothing, since its windows had theirs as they asked.
    pub fn refresh(&self, vsync: flui_platform::EventTime) {
        for window in self.all() {
            window.frames.refresh(vsync);
        }
    }

    /// The open window `id`, `None` once it closed.
    #[must_use]
    pub fn get(&self, id: WindowId) -> Option<HeadlessHostWindow> {
        let windows = self.windows.upgrade()?;
        let desktop = windows.desktop.borrow_mut();
        desktop
            .windows
            .iter()
            .find(|window| window.id == id)
            .cloned()
    }
}

impl host::Window<HeadlessLoop> for HeadlessHostWindow {
    type Shared = HeadlessWindows;
    /// A headless window is made of nothing the positions need.
    type Ref = ();

    fn open(
        owner: &HeadlessLoop,
        windows: &Rc<HeadlessWindows>,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        tracing::debug!("a window is opening");

        let mut handler_slot = Some(handler);
        let platform_state = std::rc::Rc::downgrade(&owner.state);
        let outcome = owner.with_state(|state| {
            TrackedWindows::open(
                Rc::clone(windows),
                state,
                platform_state,
                options,
                &mut handler_slot,
            )
        });
        crate::owner::call_point::retire(handler_slot);
        outcome
    }

    fn capabilities(_: &HeadlessLoop, windows: &HeadlessWindows) -> WindowCapabilities {
        windows.desktop.borrow_mut().capabilities
    }

    fn frame_inset(
        _: &HeadlessLoop,
        _: &HeadlessWindows,
        _: flui_foundation::geometry::DevicePixelRatio,
    ) -> Size<f64> {
        // A headless window draws no frame.
        Size::new(0.0, 0.0)
    }

    /// No window system, so no display.
    fn display_connection(
        _: &HeadlessLoop,
        _: &HeadlessWindows,
    ) -> std::sync::Arc<dyn flui_platform::DisplayConnection> {
        std::sync::Arc::new(crate::display_connection::NoDisplay)
    }
}

/// A simulated move of a window named a display its platform does not hold
/// ([`HeadlessHostWindow::simulate_move_to`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the platform holds no display {display:?}")]
#[non_exhaustive]
pub struct UnknownDisplay {
    /// The display the move named.
    pub display: DisplayId,
}

/// What a headless window's simulated window system holds
/// ([`HeadlessHostWindow::window_system`]).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct HeadlessWindowSystem {
    /// The drawable area and scale; `None` for a size or scale that is not a
    /// drawable area.
    pub metrics: Option<flui_foundation::geometry::WindowMetrics>,
    /// Whether the window has input focus. The headless desktop has no
    /// activation apart from focus, so this is its activation too.
    pub focused: bool,
    /// Whether the window is shown and open.
    pub visible: bool,
    /// Whether the simulated system says none of the window reaches the
    /// screen ([`HeadlessHostWindow::simulate_occlusion`]).
    pub occluded: bool,
    /// The input regions the simulated system honours for the window, as
    /// the platform's input availability says
    /// ([`HeadlessPlatform::with_input_availability`](crate::testing::HeadlessPlatform::with_input_availability)).
    pub input_capabilities: flui_platform::input::capabilities::InputCapabilities,
    /// The material the simulated system draws behind the window: the last
    /// [`WindowCommand::SetMaterial`] it applied, the one it opened on
    /// ([`WindowOptions::material`]) before any.
    pub material: WindowMaterial,
    /// The grab the simulated system holds for the window.
    pub cursor_grab: CursorGrab,
    /// Where the simulated system stacks the window.
    pub level: WindowLevel,
    /// The steps the simulated system holds the user's resize to: the last
    /// [`WindowCommand::SetResizeIncrements`] it applied.
    pub resize_increments: Option<flui_platform::WindowExtent>,
    /// The proportion the simulated system holds the user's resize to: the
    /// last [`WindowCommand::SetAspectRatio`] it applied.
    pub aspect_ratio: Option<flui_platform::AspectRatio>,
    /// How the simulated system points the user at the window: until it has
    /// the focus or takes the request back.
    pub attention: Option<flui_platform::Attention>,
    /// Whether the simulated system keeps the window out of captures.
    pub excluded_from_capture: bool,
    /// Whether the window keeps its screen on
    /// ([`WindowCommand::KeepScreenOn`]).
    pub screen_on: bool,
    /// The orientation the window last asked for
    /// ([`WindowCommand::HoldOrientation`]).
    pub orientation: Option<flui_platform::ScreenOrientation>,
    /// Where the window last told its accessibility bridge it lies, as every
    /// native window tells its own ([`WindowAccessibility::bounds_changed`](crate::host::WindowAccessibility::bounds_changed)).
    pub accessibility_bounds: Option<ScreenBounds>,
    /// What the window shows where its frames do not reach
    /// ([`HostWindow::set_uncovered_color`]): `None` before the runner told it.
    pub uncovered_color: Option<flui_painting::styling::OpaqueColor>,
}

/// The native window of the headless host.
///
/// Every window [`HeadlessPlatform`](crate::testing::HeadlessPlatform) opens is a `HeadlessHostWindow`:
/// the [`HostWindow`] a runner drives, a fully functional [`PlatformWindow`] that needs no
/// display server, owned by the headless owner loop as an OS window is owned by its backend's.
/// It is not `flui_testing::host::HeadlessWindow`, the window a `HeadlessHost` presents a UI runtime
/// into with no host at all. Beyond the trait surface it offers what a test harness needs to
/// drive a window from the outside:
///
/// - a configurable scale factor ([`Self::simulate_scale_factor_change`],
///   delivered through the resize path exactly like a native host);
/// - `request_redraw` dispatching through the window handler on the
///   owner thread, a request from another thread in the owner's next turn,
///   like a real backend's frame wire, and a request of a covered, minimized
///   or suspended window once it is seen again;
/// - programmatic event injection ([`Self::inject_event`]) and lifecycle
///   simulation (`simulate_resize` / `simulate_focus` /
///   `simulate_occlusion` / `simulate_close`), each calling the same
///   handler method a real platform would.
///
/// There is no public constructor: obtain one by opening a window on a
/// [`HeadlessPlatform`](crate::testing::HeadlessPlatform), upcasting the window the
/// returned `Rc<dyn HostWindow>` holds (not the `Rc`) to `&dyn Any`, and
/// downcasting that to `&HeadlessHostWindow`.
#[derive(Clone)]
pub struct HeadlessHostWindow {
    id: WindowId,
    state: Rc<RefCell<HeadlessHostWindowState>>,
    /// The published snapshot, shared by every clone of this window.
    window_state: Arc<WindowStateCell>,
    /// What the window's state publisher reads; the delivery holds it weakly.
    source: Rc<SnapshotSource>,
    limits: HeadlessWindowPolicy,
    delivery: Rc<WindowDelivery>,
    frames: Rc<crate::owner::headless::HeadlessFrames>,
    /// What the window holds of the table's window-level positions.
    facets: WindowFacets,
    /// Records system-Back readiness, route location and back handler.
    system_navigation: Rc<HeadlessSystemNavigation>,
    /// Builds this window's text-store host, when the platform was made
    /// pull-model.
    text_store_host: Option<TextStoreHostFactory>,
    /// The input regions last handed to the simulated OS, and every change in order.
    input_regions: Rc<RefCell<RecordedInputRegions>>,
    /// Back-reference to the platform this window was opened on, so closing
    /// it can — only once every tracked window is gone — consult the
    /// exit-policy hook exactly like a native host's close
    /// handling does (see `notify_closed`). `Weak`: a window must never
    /// keep the platform state alive past the platform's own lifetime.
    platform_state: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
    /// The windows the platform tracks, which this one leaves when it closes
    /// and whose layout [`PlatformWindow::window_at`] reads. `Weak`, as above.
    windows: RcWeak<HeadlessWindows>,
    /// The OS drag session this window can start, when the platform was given one.
    drag: Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>>,
    /// The presses the input injected into the window holds, which its drag
    /// source checks a request's press against.
    held: Arc<HeldPresses>,
    /// Carries a frame request made off the owner thread to the owner's next
    /// turn; `None` for a window opened with no owner signal.
    redraw: HeadlessRedraw,
    /// The presents made into the window's surface: each one calls its
    /// target's `pre_present_notify` first.
    presents: Arc<HeadlessPresents>,
}

// A window stays on its owner thread: another thread asks it for a frame through its redraw
// requester.
static_assertions::assert_not_impl_any!(HeadlessHostWindow: Send, Sync);

/// How many presents a headless window keeps the frame of until the simulated
/// window system shows or discards them: more than any swap chain holds.
const PRESENTS_KEPT: usize = 16;

/// The presents made into a headless window's surface: how many, and the
/// frames of those the simulated window system has neither shown nor
/// discarded yet, oldest first, as a compositor holds a window's commits.
#[derive(Debug)]
struct HeadlessPresents {
    count: std::sync::atomic::AtomicU64,
    in_flight: CrossThreadMutex<std::collections::VecDeque<flui_foundation::FrameStamp>>,
    /// The window's reports, told which presentation each present shows.
    reports: crate::owner::frame_timing::PresentationReports,
}

impl HeadlessPresents {
    /// A present of `frame` is about to be made: counted, and kept for the
    /// simulated window system to show, unless it shows no frame. The oldest
    /// kept present is forgotten past [`PRESENTS_KEPT`], and every kept one
    /// when the frame is of another surface generation.
    fn presenting(&self, frame: Option<flui_foundation::FrameStamp>) {
        self.count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.reports.presenting(frame);
        if let Some(frame) = frame {
            let mut in_flight = self.in_flight.lock();
            // A frame of another surface: the old surface's presents will never be shown.
            if in_flight
                .back()
                .is_some_and(|kept| kept.surface_generation != frame.surface_generation)
            {
                in_flight.clear();
            }
            if in_flight.len() == PRESENTS_KEPT {
                in_flight.pop_front();
            }
            in_flight.push_back(frame);
        }
    }

    /// The oldest present not yet shown or discarded, which leaves.
    fn oldest(&self) -> Option<flui_foundation::FrameStamp> {
        self.in_flight.lock().pop_front()
    }
}

/// How a [`HeadlessHostWindow`] asks its owner for a frame from another thread:
/// the frame callback is owner code, so it runs in an owner turn, coalesced
/// with any request already queued, as a native backend posts its redraw.
#[derive(Clone)]
struct OwnerRedraw {
    signal: Weak<crate::owner::signal::OwnerSignal>,
    wake: crate::owner::signal::WindowWake,
}

#[derive(Default)]
struct HeadlessSystemNavigation {
    state: RefCell<flui_platform::SystemNavigationState>,
}

impl flui_platform::PlatformSystemNavigation for HeadlessSystemNavigation {
    fn set_state(&self, state: &flui_platform::SystemNavigationState) {
        *self.state.borrow_mut() = state.clone();
    }
}

/// How a [`HeadlessHostWindow`] is asked for a frame, from any thread: on the
/// owner its handler's `frame_requested` runs now; from another thread the
/// request waits for the owner's next turn.
#[derive(Clone)]
struct HeadlessRedraw {
    window_id: WindowId,
    owner_thread: thread::ThreadId,
    /// Set once the window closed: a request after it wakes no owner turn.
    retirement: crate::owner::window_delivery::Retirement,
    /// `None` for a window opened with no owner signal.
    owner: Option<OwnerRedraw>,
}

impl flui_platform::RedrawRequester for HeadlessRedraw {
    fn request_redraw(&self) {
        if self.retirement.is_retired() {
            return;
        }
        if self.owner_thread != thread::current().id() {
            if let Some(redraw) = &self.owner
                && redraw.signal.strong_count() > 0
            {
                (redraw.wake)();
            }
            return;
        }
        if let Some(frames) = crate::owner::headless::frames_on_owner(self.window_id) {
            frames.request();
        }
    }
}

/// A popup, the size of its surface and the scale it is drawn at.
type PopupSurfaceKey = (
    PopupId,
    flui_foundation::geometry::DeviceSize,
    flui_foundation::geometry::DevicePixelRatio,
);

/// A headless window's surface target: there is no native window, so it
/// answers `Unavailable` always; it counts the frames presented into it and
/// keeps each one's frame for the simulated window system.
struct HeadlessSurface {
    /// `None` for the surface of a popup: a present there shows no frame of the window.
    presents: Option<Arc<HeadlessPresents>>,
    /// Where a keep past the close is recorded
    /// ([`HeadlessHostWindow::kept_past_close`]).
    retirement: crate::owner::window_delivery::Retirement,
}

impl raw_window_handle::HasWindowHandle for HeadlessSurface {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

impl raw_window_handle::HasDisplayHandle for HeadlessSurface {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

impl flui_platform::SurfaceTarget for HeadlessSurface {
    fn pre_present_notify(
        &self,
        frame: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
        if let Some(presents) = &self.presents {
            presents.presenting(frame);
        }
    }

    /// Records the keep, which may come while the window is still open, and
    /// changes nothing else; the window's close settles it and reports it
    /// ([`HeadlessHostWindow::kept_past_close`]). There is no native window to
    /// hide, so the close goes on as any other. A keep after the close let go
    /// of the handler does nothing.
    fn keep_past_close(&self) {
        let _first = self.retirement.keep_past_close();
    }
}

impl std::fmt::Debug for HeadlessHostWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state.borrow_mut();
        f.debug_struct("HeadlessHostWindow")
            .field("id", &self.id)
            .field("title", &state.title)
            .field("position", &state.position)
            .field("size", &state.size)
            .field("mode", &state.mode)
            .field("scale_factor", &state.scale_factor)
            .field("focused", &state.focused)
            .field("visible", &state.visible)
            .field("delivery", &self.delivery)
            .finish_non_exhaustive()
    }
}

/// Whether the simulated window system takes a verb whose capability is
/// `availability`: a closed window takes none, and an `Unavailable`
/// capability is refused as admission refuses a command.
fn takes(
    state: &HeadlessHostWindowState,
    availability: flui_platform::Availability,
) -> Result<(), Unsupported> {
    if state.closed {
        return Err(Unsupported::new(UnsupportedReason::NoWindow));
    }
    if !availability.is_available() {
        return Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform));
    }
    Ok(())
}

/// What a [`HeadlessHostWindow`] handed its simulated OS as input regions.
#[derive(Debug, Default)]
struct RecordedInputRegions {
    projection: ProjectedInputRegions,
    updates: Vec<Vec<DeviceInputRegion>>,
}
/// What the platform hands a window it opens.
struct HeadlessWindowSetup {
    /// What the window hands out of the window-level positions.
    positions: WindowPositions<()>,
    text_store_host: Option<TextStoreHostFactory>,
    /// The display the window opens on, as the system describes it; `None`
    /// when the platform has none.
    display: Option<DisplayDescription>,
    /// Where on that display the window opens, in its logical pixels.
    position: Point<f64>,
    capabilities: WindowCapabilities,
    limits: HeadlessWindowPolicy,
    /// Where the simulated screen's monitors are read, for a platform whose
    /// windows sit on one desktop.
    screen: Option<Arc<CrossThreadMutex<SimulatedDisplays>>>,
    /// Whether the window has its frames at the screen's refreshes.
    paced: bool,
    /// The size, limits and position the options ask for, checked.
    opening: flui_platform::OpeningGeometry,
    /// The live owner window resolved at open, if any.
    owner: Option<WindowId>,
}

/// The mutable state of a [`HeadlessHostWindow`].
struct HeadlessHostWindowState {
    /// Every [`PlatformWindow::set_frame_rate_hint`] the window took, in order.
    frame_rate_hints: Vec<flui_platform::FrameRateHint>,
    /// What [`PlatformWindow::mark_unsaved_work`] said last.
    marks_unsaved_work: bool,
    /// Every [`PlatformWindow::request_frame_at`] the window took, in order.
    timed_frame_requests: Vec<Option<flui_platform::EventTime>>,
    /// Every [`WindowCommand::SetMaterial`] the window applied, in order.
    materials: Vec<WindowMaterial>,
    /// The material the simulated system draws behind the window now.
    material: WindowMaterial,
    title: String,
    /// The outer top-left corner, in the logical pixels of the window's
    /// [`display`](Self::display) from its corner. This host draws no frame,
    /// so the outer rectangle and the content area are the same.
    position: Point<f64>,
    size: Size<f64>,
    mode: WindowMode,
    /// The rectangle the window returns to from a mode other than normal.
    normal_geometry: Option<ModelBounds>,
    constraints: SizeConstraints,
    resizable: bool,
    frame: WindowFrame,
    scale_factor: flui_foundation::geometry::DevicePixelRatio,
    /// Whether the last simulated scale was refused, so a run of refusals
    /// is reported once.
    scale_streak: crate::display::scale::ScaleStreak,
    focused: bool,
    visible: bool,
    occluded: bool,
    /// The window system gives the window no frame and says nothing of it.
    held_unsaid: bool,
    execution: flui_platform::WindowExecutionState,
    insets: flui_platform::WindowInsets,
    closed: bool,

    brightness: Brightness,
    cursor: Cursor,
    /// The grab the simulated window system holds; let go when the window
    /// loses the focus.
    cursor_grab: CursorGrab,
    level: WindowLevel,
    /// The steps and the proportion the last commands asked the user's
    /// resize to keep ([`HeadlessHostWindow::window_system`]).
    resize_increments: Option<flui_platform::WindowExtent>,
    aspect_ratio: Option<flui_platform::AspectRatio>,
    icon: Option<flui_platform::WindowIcon>,
    /// What the window asks of its user while it has no focus.
    attention: Option<flui_platform::Attention>,
    excluded_from_capture: bool,
    screen_on: bool,
    orientation: Option<flui_platform::ScreenOrientation>,
    /// The display this window is on; `None` when the platform has no displays.
    display: Option<DisplayId>,
    /// What the simulated window system lets this window do now.
    capabilities: WindowCapabilities,
    /// A snapshot the simulated window system reported in place of what the
    /// model says ([`HeadlessHostWindow::simulate_state`]), until the model changes.
    reported: Option<WindowState>,
    /// What [`HeadlessHostWindow::simulate_interaction`] last said.
    interaction: WindowInteraction,
    uncovered_color: Option<flui_painting::styling::OpaqueColor>,
    /// Where the accessibility bridge was last told the window lies.
    bridge_bounds: Option<ScreenBounds>,
    /// The popups on the screen, in the order they opened.
    popups: ShownPopups,
    /// The menus it has in the system's menu bar.
    menu_bar: Option<MenuBarPicture>,
    /// Those whose surface the handler was told of, as it was last told.
    popup_surfaces: Vec<PopupSurfaceKey>,
    /// The open window that owned this window at open, if any.
    owner: Option<WindowId>,
}

/// A rectangle as the simulated window system holds it: the numbers a test
/// gave it, which may describe no window. A snapshot is built from it the
/// way a host builds one from its window system's report
/// ([`WindowGeometry::try_new`]).
#[derive(Debug, Clone, Copy)]
struct ModelBounds {
    /// The display the position is on, and the point in its logical pixels.
    position: Option<(DisplayId, Point<f64>)>,
    size: Size<f64>,
}

/// Where a display sits on the simulated desktop, in device pixels, and how
/// many device pixels make one of its logical pixels: what turns a position on
/// it into a desktop point.
#[derive(Debug, Clone, Copy)]
struct DesktopFrame {
    origin: Point<f64>,
    scale: flui_foundation::geometry::DevicePixelRatio,
}

impl DesktopFrame {
    fn of(display: &DisplayDescription) -> Self {
        let origin = display.origin.get();
        Self {
            origin: Point::new(f64::from(origin.x), f64::from(origin.y)),
            scale: display.scale_factor,
        }
    }

    /// `at`, in the display's logical pixels, as a desktop point.
    fn desktop(self, at: Point<f64>) -> Point<f64> {
        Point::new(
            self.origin.x + self.scale.to_device(at.x),
            self.origin.y + self.scale.to_device(at.y),
        )
    }

    /// The desktop point `desktop` in the display's logical pixels, from its
    /// corner: the inverse of [`Self::desktop`].
    fn on_display(self, desktop: Point<f64>) -> Point<f64> {
        Point::new(
            self.scale.to_logical(desktop.x - self.origin.x),
            self.scale.to_logical(desktop.y - self.origin.y),
        )
    }
}

impl HeadlessHostWindowState {
    /// Whether the window is covered, minimized or suspended. A window that is
    /// only hidden is not one: a host opens a window hidden and shows it with
    /// its first frame.
    fn puts_nothing_on_screen(&self) -> bool {
        self.occluded
            || (self.mode == WindowMode::Minimized
                && self.capabilities.observes_minimized().is_available())
            || self.execution == flui_platform::WindowExecutionState::Suspended
    }

    /// Where the window lies on the simulated screen, in device pixels: its
    /// position on its display's `frame` and its size at its scale. This host
    /// draws no frame, so the content is the whole window. `None` for a
    /// window on no display or a size that is no rectangle.
    fn screen_bounds(&self, frame: Option<DesktopFrame>) -> Option<ScreenBounds> {
        let corner = frame?.desktop(self.position);
        // `as` saturates and reads NaN as zero, as a coordinate must.
        let origin = Point::new(snap(corner.x) as i32, snap(corner.y) as i32);
        let window = Bounds::new(origin, device_size(self.size, self.scale_factor));
        ScreenBounds::try_new(window, window).ok()
    }

    fn geometry(&self) -> ModelBounds {
        ModelBounds {
            position: self.display.map(|display| (display, self.position)),
            size: self.size,
        }
    }

    /// `size` as the host ends up with it: raised to the window's minimum,
    /// lowered to its maximum and to the largest window the host allows.
    fn clamp_size(&self, size: Size<f64>, limits: &HeadlessWindowPolicy) -> Size<f64> {
        // The simulated window system draws no surface past the largest one a
        // renderer draws, as every native host clamps a window extent
        // (`window::state::device_extent`); its sizes are logical, so only
        // the clamp applies, not the device grid.
        let largest = self
            .scale_factor
            .to_logical(f64::from(flui_platform::MAX_SURFACE_EXTENT));
        let held = crate::window::state::held_to(size, self.constraints);
        Self::clamp_to_host(
            Size::new(held.width.min(largest), held.height.min(largest)),
            limits,
        )
    }

    fn clamp_to_host(size: Size<f64>, limits: &HeadlessWindowPolicy) -> Size<f64> {
        match limits.max_window_size {
            Some(max) => Size::new(size.width.min(max.width), size.height.min(max.height)),
            None => size,
        }
    }

    fn remember_normal(&mut self) {
        if self.mode == WindowMode::Normal {
            self.normal_geometry = Some(self.geometry());
        }
    }

    /// Enter `mode` the way the host does: maximized fills the usable area of
    /// the window's `display` and fullscreen the whole display (as far as the
    /// host allows), minimized keeps the bounds, and normal returns to the
    /// remembered rectangle, on its display. A host that declines maximizing
    /// leaves the window as it was.
    fn enter_mode(
        &mut self,
        mode: WindowMode,
        limits: &HeadlessWindowPolicy,
        display: Option<flui_platform::DisplayBounds>,
    ) {
        match mode {
            WindowMode::Normal => {
                if let Some(normal) = self.normal_geometry.take() {
                    if let Some((display, position)) = normal.position {
                        self.display = Some(display);
                        self.position = position;
                    }
                    self.size = normal.size;
                }
                self.mode = WindowMode::Normal;
            }
            WindowMode::Minimized => {
                self.remember_normal();
                self.mode = WindowMode::Minimized;
                self.focused = false;
                self.popups.leave();
            }
            WindowMode::Maximized if limits.refuses_maximize => {}
            WindowMode::Maximized | WindowMode::Fullscreen => {
                self.remember_normal();
                if let Some(bounds) = display {
                    let area = if mode == WindowMode::Maximized {
                        bounds.usable()
                    } else {
                        flui_foundation::geometry::Rect::from_origin_size(
                            Point::new(0.0, 0.0),
                            bounds.extent(),
                        )
                    };
                    self.position = area.min;
                    self.size = Self::clamp_to_host(area.size(), limits);
                }
                self.mode = mode;
            }
            // `WindowMode` grows; a mode this host does not know changes nothing.
            _ => {}
        }
    }
}

/// Where a popup of the window `model` describes may go: the work areas of the
/// monitors of its desktop (`screen`) around its content, or inside it alone
/// for a window on no desktop or no display.
fn popup_area(
    model: &HeadlessHostWindowState,
    screen: Option<&CrossThreadMutex<SimulatedDisplays>>,
) -> PopupArea {
    let areas = || {
        let displays = screen?.lock();
        let on = displays.snapshot.get(model.display?)?;
        // This host draws no frame, so the content starts at the corner.
        let content = DesktopFrame::of(on).desktop(model.position);
        work_areas(&displays.snapshot, content, model.scale_factor)
    };
    areas().map_or(PopupArea::Inside, PopupArea::Screen)
}

/// The snapshot the model describes, as this window's capabilities let the
/// host observe it: no position without `observes_position`, no minimized
/// mode without `observes_minimized`, and no frame while fullscreen. A
/// closed window is detached; a size or scale that is not a drawable area
/// reports no metrics. The hover is what the last hover report said. A
/// snapshot the window system reported is read as it was reported. A
/// rectangle or size of the model that describes no window, as a window
/// system's report can, costs the sample its geometry and nothing else.
fn sample_window_state(
    model: &HeadlessHostWindowState,
    hovered: bool,
    popup_area: PopupArea,
) -> Sample {
    if let Some(reported) = &model.reported {
        return Sample::from(reported.clone());
    }
    let capabilities = &model.capabilities;
    let observed = |bounds: ModelBounds| {
        let position = bounds
            .position
            .filter(|_| capabilities.observes_position().is_available())
            .map(|(display, at)| WindowPosition::try_new(display, at))
            .transpose()?;
        WindowGeometry::try_new(position, bounds.size)
    };
    let mode = match model.mode {
        WindowMode::Minimized if !capabilities.observes_minimized().is_available() => {
            WindowMode::Normal
        }
        mode => mode,
    };
    let execution = if model.closed {
        flui_platform::WindowExecutionState::Detached
    } else {
        model.execution
    };
    let geometry = observed(model.geometry()).and_then(|outer| {
        Ok(SampledGeometry {
            outer,
            content: outer.extent(),
            // No frame, so the rectangle is all content.
            normal: model
                .normal_geometry
                .map(|bounds| {
                    observed(bounds).map(|outer| NormalGeometry::new(outer, outer.extent()))
                })
                .transpose()?,
        })
    });
    Sample::read(geometry, |state| {
        let state = state
            .with_mode(mode)
            .with_visible(model.visible && !model.closed)
            .with_title(Some(model.title.clone()))
            .with_constraints(model.constraints)
            .with_resizable(model.resizable)
            .with_frame(if model.mode == WindowMode::Fullscreen {
                WindowFrame::None
            } else {
                model.frame
            })
            .with_display(model.display)
            .with_popup_area(popup_area);
        // This host has no activation apart from focus.
        ReportedFacts {
            metrics: flui_foundation::geometry::WindowMetrics::from_logical(
                model.size,
                model.scale_factor,
            )
            .ok(),
            brightness: model.brightness,
            insets: model.insets,
            execution,
            occluded: model.occluded,
            hovered,
            focus: WindowFocus::reported(model.focused, model.focused),
            capabilities: *capabilities,
            interaction: model.interaction,
            cursor_grab: model.cursor_grab,
            level: model.level,
            backdrop: model.material != WindowMaterial::Opaque,
        }
        .onto(state)
    })
}

/// The sample `source` gives now, for the window's state cell.
fn sample_of<'a>(
    source: &'a SnapshotSource,
    delivery: &'a WindowDelivery,
) -> impl FnOnce() -> Sample + 'a {
    move || {
        let model = source.model.borrow();
        let area = popup_area(&model, source.screen.as_deref());
        sample_window_state(&model, delivery.hovered(), area)
    }
}

/// What a window's state publisher reads: the model standing in for the OS,
/// held by every clone of the window.
struct SnapshotSource {
    cell: Arc<WindowStateCell>,
    model: Rc<RefCell<HeadlessHostWindowState>>,
    /// Where the monitors of the window's desktop are read; `None` for a
    /// window placed on no desktop.
    screen: Option<Arc<CrossThreadMutex<SimulatedDisplays>>>,
    delivery: RcWeak<WindowDelivery>,
}

impl SnapshotSource {
    fn read(&self) -> Publication {
        self.delivery
            .upgrade()
            .map_or(Publication::Unchanged, |delivery| {
                self.cell.refresh(&delivery, sample_of(self, &delivery))
            })
    }
}

impl HeadlessHostWindow {
    fn new(
        id: WindowId,
        options: WindowOptions,
        platform_state: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
        windows: RcWeak<HeadlessWindows>,
        host: HeadlessWindowSetup,
        delivery: WindowDelivery,
    ) -> Self {
        let HeadlessWindowSetup {
            positions,
            text_store_host,
            display,
            position,
            capabilities,
            limits,
            paced,
            screen,
            opening,
            owner,
        } = host;
        let display_bounds = display.as_ref().map(|display| display.bounds);
        let frame = display.as_ref().map(DesktopFrame::of);
        let mut model = HeadlessHostWindowState {
            frame_rate_hints: Vec::new(),
            marks_unsaved_work: false,
            timed_frame_requests: Vec::new(),
            materials: Vec::new(),
            material: if capabilities.material().is_available() {
                options.material
            } else {
                WindowMaterial::Opaque
            },
            title: options.title.clone(),
            position,
            size: opening.content.get(),
            mode: WindowMode::Normal,
            normal_geometry: None,
            constraints: opening.constraints,
            resizable: options.resizable,
            frame: options.frame.at_open(&capabilities),
            scale_factor: flui_foundation::geometry::DevicePixelRatio::ONE,
            scale_streak: crate::display::scale::ScaleStreak::default(),
            focused: true,
            execution: flui_platform::WindowExecutionState::Running,
            insets: flui_platform::WindowInsets::ZERO,
            visible: options.visible,
            occluded: false,
            held_unsaid: false,
            closed: false,

            brightness: Brightness::default(),
            cursor: Cursor::Icon(CursorIcon::default()),
            cursor_grab: CursorGrab::None,
            level: WindowLevel::Normal,
            resize_increments: None,
            aspect_ratio: None,
            icon: options
                .icon
                .clone()
                .filter(|_| capabilities.sets_icon().is_available()),
            attention: None,
            excluded_from_capture: options.excluded_from_capture
                && capabilities.excludes_from_capture().is_available(),
            screen_on: false,
            orientation: None,
            display: display.as_ref().map(|display| display.id),
            capabilities,
            reported: None,
            interaction: WindowInteraction::None,
            uncovered_color: None,
            bridge_bounds: None,
            popups: ShownPopups::default(),
            menu_bar: None,
            popup_surfaces: Vec::new(),
            owner,
        };
        model.size = model.clamp_size(opening.content.get(), &limits);
        if capabilities.permits(&WindowCommand::SetMode(options.mode)) {
            model.enter_mode(options.mode, &limits, display_bounds);
        }
        let window_state = Arc::new(WindowStateCell::open(sample_window_state(
            &model,
            false,
            popup_area(&model, screen.as_deref()),
        )));
        let state = Rc::new(RefCell::new(model));
        let delivery = Rc::new(delivery);
        let frames = crate::owner::headless::HeadlessFrames::of(&delivery, paced);
        crate::owner::headless::register_window_frames(id, &frames);
        let source = Rc::new(SnapshotSource {
            cell: Arc::clone(&window_state),
            model: Rc::clone(&state),
            screen,
            delivery: Rc::downgrade(&delivery),
        });
        delivery.publish_through_owner(&source, SnapshotSource::read);
        let redraw_retirement = delivery.retirement();
        let reports = delivery.presentation_reports();
        let window = Self {
            id,
            state,
            window_state,
            source,
            limits,
            delivery,
            frames,
            facets: positions.for_window(&()),
            system_navigation: Rc::default(),
            text_store_host,
            input_regions: Rc::default(),
            platform_state,
            windows,
            drag: None,
            held: Arc::default(),
            redraw: HeadlessRedraw {
                window_id: id,
                owner_thread: thread::current().id(),
                retirement: redraw_retirement,
                owner: None,
            },
            presents: Arc::new(HeadlessPresents {
                count: std::sync::atomic::AtomicU64::new(0),
                in_flight: CrossThreadMutex::default(),
                reports,
            }),
        };
        window.tell_bridge_bounds(frame);
        window
    }

    /// The open window that owned this window when it opened, or `None` if
    /// unowned or if the requested owner was not open.
    #[must_use]
    pub fn owner(&self) -> Option<WindowId> {
        self.state.borrow().owner
    }

    /// Display `id` as the platform describes it now; `None` when the
    /// platform is gone or holds no such display.
    fn display(&self, id: DisplayId) -> Option<DisplayDescription> {
        self.platform_state.upgrade()?.borrow_mut().display(id)
    }

    /// The window's display as the platform describes it now; `None` when
    /// the window is on none, or the platform is gone or no longer holds it.
    fn current_display(&self) -> Option<DisplayDescription> {
        let display = self.state.borrow_mut().display?;
        self.display(display)
    }

    /// Tell the accessibility bridge where the window lies on its display's
    /// `frame`, when that changed since it was last told, as a native window
    /// does, and keep what it was told once it returns: the model's borrow is
    /// released while the bridge runs. The frame is passed in: a window that
    /// opens does so under the platform's borrow.
    fn tell_bridge_bounds(&self, frame: Option<DesktopFrame>) {
        let due = {
            let state = self.state.borrow_mut();
            state
                .screen_bounds(frame)
                .filter(|bounds| state.bridge_bounds != Some(*bounds))
        };
        if let Some(bounds) = due {
            self.facets.accessibility.bounds_changed(bounds);
            self.state.borrow_mut().bridge_bounds = Some(bounds);
        }
    }

    /// The model changed: publish what it says now, and raise the handler's
    /// `state_changed` after the cell's lock is released when the revision
    /// grew. Only a change of the model ends a snapshot reported in its
    /// place ([`Self::simulate_state`]); a read never does.
    fn publish_state(&self) {
        let withheld = {
            let mut state = self.state.borrow_mut();
            state.reported = None;
            state.puts_nothing_on_screen() || state.held_unsaid
        };
        self.frames.withhold(withheld);
        self.tell_bridge_bounds(self.current_display().as_ref().map(DesktopFrame::of));
        let mut first = FirstPanic::new();
        first.contain(|| {
            self.source
                .cell
                .publish_report(&self.delivery, sample_of(&self.source, &self.delivery));
        });
        first.contain(|| self.frames.deliver_owed());
        // After the state that says why.
        self.report_left_popups(&mut first);
        first.resume();
    }

    /// Tell the handler of the surfaces its popups gained, and before of those they lost: a
    /// surface goes before the popup is reported gone.
    fn follow_popup_surfaces(&self, first: &mut FirstPanic) {
        let (lost, shown) = {
            let state = &mut *self.state.borrow_mut();
            let scale = state.scale_factor;
            let popups = state.popups.as_slice().iter();
            let now: Vec<PopupSurfaceKey> = popups
                .map(|show| (show.id, device_size(show.page.size.get(), scale), scale))
                .collect();
            let before = std::mem::replace(&mut state.popup_surfaces, now.clone());
            let held = |id: PopupId| now.iter().any(|(of, ..)| *of == id);
            let lost: Vec<PopupId> = (before.iter().map(|(id, ..)| *id))
                .filter(|id| !held(*id))
                .collect();
            let shown = now.into_iter().filter(|key| !before.contains(key));
            (lost, shown.collect::<Vec<_>>())
        };
        for popup in lost.into_iter().rev() {
            let release = PopupSurfaceChange::Release;
            first.contain(|| self.delivery.dispatch_popup_surface(popup, release));
        }
        for (popup, size, scale) in shown {
            // A handler that heard of another may have closed this one, or changed it again.
            let key = (popup, size, scale);
            if !self.state.borrow().popup_surfaces.contains(&key) {
                continue;
            }
            let target = Arc::new(HeadlessSurface {
                presents: None,
                retirement: self.delivery.retirement(),
            });
            let surface = PopupSurfaceChange::Shown(PopupSurface::new(target, size, scale));
            first.contain(|| self.delivery.dispatch_popup_surface(popup, surface));
        }
    }

    /// Report the popups the window took away, or did not show, while it was off
    /// the screen.
    fn report_left_popups(&self, first: &mut FirstPanic) {
        self.follow_popup_surfaces(first);
        let left = self.state.borrow_mut().popups.take_left();
        for popup in left {
            let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
            first.contain(|| self.delivery.dispatch_popup(popup, gone));
        }
    }

    /// The whole close teardown, in the order both production backends run it:
    /// hide, deliver `closed`, drop the window from tracking, let go of its
    /// handler, and consult the exit policy only once nothing is tracked any
    /// more.
    ///
    /// Mirrors the native hosts' close path. Two of their steps have
    /// no analogue here and are deliberately absent rather than forgotten:
    /// there is no native handle to hide beyond the state flag, and
    /// `forget_window` has nothing to forget because this backend's data
    /// transfer is the null source.
    ///
    /// Reached from both routes — [`WindowCommand::Close`] and
    /// [`Self::simulate_close`] — so the two cannot drift apart.
    fn complete_close(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.visible = false;
            state.closed = true;
            state.popups.clear();
        }
        if let Some(screen) = &self.source.screen {
            screen.lock().windows.retain(|(id, _)| *id != self.id);
        }
        // The steps below run user code (the state publication, `closed` and
        // the deliveries queued ahead of it, the facets' detach, the exit
        // policy, the handler's release). Every step runs whichever one
        // before it panics: `closed` is already set, so nothing later
        // releases what this close skips. The first panic resumes at the end.
        let mut failure = FirstPanic::new();
        // Hidden and detached, in one revision, before the window is gone.
        failure.contain(|| self.publish_state());
        failure.contain(|| self.delivery.dispatch_close());
        // What the window-level positions put on the window goes with it.
        failure.contain(|| self.facets.text.detach());
        failure.contain(|| self.facets.accessibility.detach());
        failure.contain(|| self.notify_closed());
        // After the exit-policy consult, never before: a hook that inspects
        // the window it was just told about must not find its handler
        // already gone. Its fate is settled once the handler, which owns the
        // renderer, let go: a keep recorded before then, while the window was
        // open or by that release, is the one reported.
        failure.contain(|| self.delivery.clear());
        failure.resume();
    }

    /// Whether the window's surface target was asked, before the close let
    /// go of the window's handler, to keep the native window past the close
    /// ([`SurfaceTarget::keep_past_close`](flui_platform::SurfaceTarget::keep_past_close)):
    /// what a native host then hides instead of destroying. The window is
    /// closed to the application all the same.
    #[must_use]
    pub fn kept_past_close(&self) -> bool {
        self.delivery.retirement().is_kept()
    }

    /// The system-navigation state last delivered to this window.
    #[must_use]
    pub fn system_navigation_state(&self) -> flui_platform::SystemNavigationState {
        self.system_navigation.state.borrow().clone()
    }

    /// Deliver a system Back request to this window's handler when the window
    /// currently reports `handles_back == true`, returning whether it was
    /// delivered.
    pub fn simulate_system_back(&self) -> bool {
        if !self.system_navigation.state.borrow().handles_back {
            return false;
        }
        self.delivery.dispatch_back_requested();
        true
    }

    /// Removes this window from the platform's own tracking and, only once
    /// every window this platform knows about is gone, asks the application's
    /// handler ([`crate::AppHandler::exit_policy`]) exactly as a native
    /// host's close handling does; with no handler bound the
    /// platform keeps running.
    ///
    /// The handler is asked, and told of the quit, with the state lock
    /// released (ADR-0039): its body (`flui-app`'s `AppRuntime::should_exit`)
    /// drops removed UI runtime state, whose destructors may call back into
    /// this platform (a dispose hook opening another window, say).
    fn notify_closed(&self) {
        let Some(platform_state) = self.platform_state.upgrade() else {
            return;
        };
        if let Some(windows) = self.windows.upgrade() {
            windows.forget(self.id);
        }
        consult_exit_policy(&platform_state);
    }

    /// How many times the frame pump has called
    /// [`SurfaceTarget::pre_present_notify`](flui_platform::SurfaceTarget::pre_present_notify) on this window's surface target — one per
    /// presented frame, before the present, is the contract.
    #[must_use]
    pub fn pre_present_notifies(&self) -> u64 {
        self.presents
            .count
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Simulate the window system showing the oldest present of this window it
    /// has neither shown nor discarded, at `at`, on a display refreshing every
    /// `refresh` where it names a period, as a compositor's presentation event
    /// for a commit does: the report names the frame that present carried
    /// ([`FramePresented::frame`](flui_platform::FramePresented::frame)), and
    /// the window's next frame request carries it
    /// ([`FrameRequest::presented`](flui_platform::FrameRequest::presented)).
    /// Returns the frame shown, `None` when no present waits.
    ///
    /// A headless window has no screen, so this is the only report it makes,
    /// and it is treated as a real host's: a report of a frame no newer than
    /// one already reported, or shown before it, is dropped; a time ahead of
    /// the event clock is carried with its stamp while it lies within the
    /// host's report lead (`REPORT_LEAD`); and a time further ahead is no time
    /// of a frame, and the report is dropped. A closed window shows nothing,
    /// and one whose capabilities say its window system reports no
    /// presentation
    /// ([`WindowCapabilities::reports_presentation`](flui_platform::WindowCapabilities::reports_presentation))
    /// shows the present without reporting it.
    pub fn simulate_presented(
        &self,
        at: flui_platform::EventTime,
        refresh: Option<flui_platform::RefreshPeriod>,
    ) -> Option<flui_foundation::FrameStamp> {
        let reports = {
            let state = self.state.borrow_mut();
            if state.closed {
                return None;
            }
            state.capabilities.reports_presentation().is_available()
        };
        let frame = self.presents.oldest()?;
        if reports {
            let mut presented = flui_platform::FramePresented::new(frame, at);
            if let Some(refresh) = refresh {
                presented = presented.refresh(refresh);
            }
            self.presents.reports.report(presented);
        }
        Some(frame)
    }

    /// Simulate the window system discarding the oldest present of this
    /// window it has neither shown nor discarded, as a compositor discards a
    /// commit a later one replaced before it reached the screen
    /// (`wp_presentation_feedback.discarded`): no report ever names it.
    /// Returns the frame discarded, `None` when no present waits.
    pub fn simulate_discarded(&self) -> Option<flui_foundation::FrameStamp> {
        self.presents.oldest()
    }

    /// Every input-region set this window handed its simulated OS, in device pixels and
    /// delivery order: one entry per change of the projection, scale or display.
    #[must_use]
    pub fn input_region_updates(&self) -> Vec<Vec<DeviceInputRegion>> {
        self.input_regions.borrow_mut().updates.clone()
    }
    /// What the simulated window system holds for this window now, read from
    /// its model and never through the snapshot: what a conformance fixture
    /// compares the snapshot with, as a native fixture reads the operating
    /// system.
    #[must_use]
    pub fn window_system(&self) -> HeadlessWindowSystem {
        let input_capabilities = self.delivery.input_capabilities();
        let state = self.state.borrow_mut();
        HeadlessWindowSystem {
            input_capabilities,
            material: state.material,
            metrics: flui_foundation::geometry::WindowMetrics::from_logical(
                state.size,
                state.scale_factor,
            )
            .ok(),
            focused: state.focused,
            visible: state.visible && !state.closed,
            occluded: state.occluded,
            cursor_grab: state.cursor_grab,
            level: state.level,
            resize_increments: state.resize_increments,
            aspect_ratio: state.aspect_ratio,
            attention: state.attention,
            excluded_from_capture: state.excluded_from_capture,
            screen_on: state.screen_on && !state.closed,
            orientation: state.orientation.filter(|_| !state.closed),
            accessibility_bounds: state.bridge_bounds,
            uncovered_color: state.uncovered_color,
        }
    }

    /// The icon the simulated window system shows for the window: the one it
    /// opened with or the last [`WindowCommand::SetIcon`] it applied; `None`
    /// for the application's own.
    #[must_use]
    pub fn icon(&self) -> Option<flui_platform::WindowIcon> {
        self.state.borrow_mut().icon.clone()
    }

    /// The menus the window has in the simulated system's menu bar
    /// ([`WindowCommand::MenuBar`]).
    #[must_use]
    pub fn menu_bar(&self) -> Option<MenuBarPicture> {
        self.state.borrow().menu_bar.clone()
    }

    /// The popups of the window on the simulated screen, in the order they
    /// opened, each as it was last shown ([`WindowCommand::Popup`]). They
    /// leave as the window is hidden, minimized or closed.
    #[must_use]
    pub fn popups(&self) -> Vec<PopupShow> {
        self.state.borrow().popups.as_slice().to_vec()
    }

    /// Every frame-rate hint the window took, oldest first.
    #[must_use]
    pub fn frame_rate_hints(&self) -> Vec<flui_platform::FrameRateHint> {
        self.state.borrow_mut().frame_rate_hints.clone()
    }

    /// Whether the window says that it holds unsaved work
    /// ([`PlatformWindow::mark_unsaved_work`]).
    #[must_use]
    pub fn marks_unsaved_work(&self) -> bool {
        self.state.borrow().marks_unsaved_work
    }

    /// Every timed frame request the window took
    /// ([`PlatformWindow::request_frame_at`]), oldest first: an instant asked
    /// for, or `None` for a withdrawal.
    #[must_use]
    pub fn timed_frame_requests(&self) -> Vec<Option<flui_platform::EventTime>> {
        self.state.borrow().timed_frame_requests.clone()
    }

    /// Every material the window applied, oldest first.
    #[must_use]
    pub fn materials(&self) -> Vec<WindowMaterial> {
        self.state.borrow_mut().materials.clone()
    }

    /// The cursor the simulated window system shows over the window: the
    /// last one [`PlatformWindow::set_cursor`] took.
    #[must_use]
    pub fn cursor(&self) -> Cursor {
        self.state.borrow().cursor.clone()
    }

    /// Inject a platform input event for testing.
    /// Delivers to the window handler's `input`.
    pub fn inject_event(&self, event: PlatformInput) -> DispatchEventResult {
        self.held.observe(&event);
        self.delivery.dispatch_input(event)
    }

    /// Simulate the window system reporting `state` for this window, as a
    /// replay of a `window_state` recording does. It is published as any read
    /// of the window system is, through [`WindowState::successor`]: the
    /// revision is the one this window's history earns, not `state`'s, a
    /// snapshot with the same facts publishes nothing, and the capabilities
    /// stay this window's publication, or become a new one of its own when
    /// they differ (ADR-0341). Fires the handler's `state_changed` when the
    /// snapshot differs, and returns what was published.
    ///
    /// Reads answer with `state` until a simulation or a command changes the
    /// window's own model, which publishes what the model says again.
    pub fn simulate_state(&self, state: WindowState) -> WindowState {
        self.state.borrow_mut().reported = Some(state);
        self.source
            .cell
            .publish_report(&self.delivery, sample_of(&self.source, &self.delivery))
    }

    /// Simulate a resize for testing. Fires the handler's `state_changed` when the
    /// snapshot differs; a size that is not a drawable area keeps the metrics
    /// the snapshot already holds.
    pub fn simulate_resize(&self, width: f64, height: f64) {
        self.state.borrow_mut().size = Size::new(width, height);
        self.publish_state();
    }

    /// Simulate the user (or the OS) moving the window to `position`, outer
    /// top-left in the logical pixels of the display it is on, from that
    /// display's corner ([`Self::simulate_move_to`] moves it to another
    /// display). This host draws no frame, so that is also where its content
    /// starts: [`PlatformWindow::window_at`] answers from it. Fires the
    /// handler's `state_changed` when the snapshot differs.
    pub fn simulate_move(&self, position: Point<f64>) {
        self.state.borrow_mut().position = position;
        self.publish_state();
    }

    /// Simulate the user starting or ending a placement of the window through
    /// the window system (dragging its frame, a caption button): the snapshot
    /// reports `interaction` until it is ended, so the moves made meanwhile are
    /// the user's. Fires the handler's `state_changed` when the snapshot
    /// differs.
    pub fn simulate_interaction(&self, interaction: WindowInteraction) {
        self.state.borrow_mut().interaction = interaction;
        self.publish_state();
    }

    /// Simulate a monitor DPI change for testing: the scale factor moves with
    /// no logical size change, and the snapshot's metrics carry the new scale.
    /// The number is read as an operating system's is, by the hosts' one rule:
    /// one that is not a finite positive ratio reads as the base ratio and is
    /// reported once per run of them.
    pub fn simulate_scale_factor_change(&self, scale_factor: f64) {
        let refused = {
            let mut state = self.state.borrow_mut();
            let (ratio, refused) = state.scale_streak.read(scale_factor, "simulated scale");
            state.scale_factor = ratio;
            refused
        };
        if let Some(refused) = refused {
            refused.report();
        }
        self.publish_state();
    }

    /// Simulate focus change for testing. Fires the handler's `state_changed` when the
    /// snapshot differs.
    pub fn simulate_focus(&self, focused: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.focused = focused;
            // The simulated window system lets a grab go with the focus, and
            // a request for attention with its answer, as every native one
            // does.
            if focused {
                state.attention = None;
            } else {
                state.cursor_grab = CursorGrab::None;
            }
        }
        self.publish_state();
    }

    /// Simulate the pointer entering (`true`) or leaving the window's content,
    /// through the one hover report every host uses. Fires the handler's `state_changed`
    /// when the snapshot differs; a closed window ignores the report.
    pub fn simulate_hover(&self, hovered: bool) {
        if self.state.borrow_mut().closed {
            return;
        }
        self.delivery.report_hover(hovered);
    }

    /// Simulate an owner-thread insets report: the safe area, the keyboard
    /// and its motion, the system-gesture edges. Closed and detached windows
    /// ignore the report.
    pub fn simulate_insets(&self, insets: flui_platform::WindowInsets) {
        {
            let mut state = self.state.borrow_mut();
            if state.closed || state.execution == flui_platform::WindowExecutionState::Detached {
                return;
            }
            state.insets = insets;
        }
        self.publish_state();
    }

    /// Simulate reversible native execution eligibility; terminal close stays terminal.
    pub fn simulate_execution_state(&self, execution: flui_platform::WindowExecutionState) {
        {
            let mut state = self.state.borrow_mut();
            if state.closed {
                return;
            }
            state.execution = execution;
        }
        self.publish_state();
    }

    /// Simulate the window system covering the window, or showing it again:
    /// the window stays shown and its snapshot says occluded. Fires the
    /// handler's `state_changed` when the snapshot differs. Hiding is
    /// [`WindowCommand::Hide`].
    pub fn simulate_occlusion(&self, occluded: bool) {
        self.state.borrow_mut().occluded = occluded;
        self.publish_state();
    }

    /// Simulate a window system that gives the window no frame and says
    /// nothing of it, or gives frames again: AppKit until its occlusion notice
    /// comes, or a compositor whose `xdg_toplevel` has no `suspended` state.
    /// The snapshot stays as it was, and a frame asked for meanwhile comes
    /// once frames are given again.
    pub fn simulate_frames_held(&self, held: bool) {
        self.state.borrow_mut().held_unsaid = held;
        self.publish_state();
    }

    /// Simulate the system light/dark appearance this window observes. Fires
    /// the handler's `state_changed` when the snapshot differs; closed windows ignore the
    /// report.
    pub fn simulate_brightness(&self, brightness: Brightness) {
        {
            let mut state = self.state.borrow_mut();
            if state.closed {
                return;
            }
            state.brightness = brightness;
        }
        self.publish_state();
    }

    /// Simulate the window system revising what it lets this window do, as a
    /// compositor that stops honouring a request does. Fires
    /// the handler's `state_changed` when the snapshot differs, with the capabilities at
    /// a new revision; a closed window ignores the report.
    pub fn simulate_capabilities(&self, capabilities: WindowCapabilities) {
        {
            let mut state = self.state.borrow_mut();
            if state.closed {
                return;
            }
            state.capabilities = without_native_views(capabilities);
            if !capabilities.popups().is_available() {
                state.popups.leave();
            }
        }
        self.publish_state();
    }

    /// Inject `event` as popup `id` reports it, at a point that counts from the corner of its
    /// page: the handler's `popup_input` hears it. A popup the window does not show reports
    /// nothing, and the answer is that of an input nobody took.
    pub fn inject_popup_event(&self, id: PopupId, event: PlatformInput) -> DispatchEventResult {
        let shown = (self.state.borrow().popups.as_slice().iter()).any(|shown| shown.id == id);
        if shown {
            self.delivery.dispatch_popup_input(id, event)
        } else {
            DispatchEventResult::default()
        }
    }

    /// Simulate the user in the menus this window has in the system's menu bar.
    pub fn simulate_menu_bar(&self, event: MenuBarEvent) {
        self.delivery.dispatch_menu_bar(event);
    }

    /// What the simulated system is answered as it asks whether entry `id` of
    /// those menus can be chosen.
    #[must_use]
    pub fn is_menu_entry_enabled(&self, id: MenuEntryId) -> bool {
        self.delivery.is_menu_entry_enabled(id)
    }

    /// Simulate the platform's own drag gesture completing on `press`: what it is given to
    /// carry ([`WindowHandler::lift`]). A closed window gives nothing.
    #[must_use]
    pub fn simulate_lift(
        &self,
        press: flui_foundation::PressId,
    ) -> Option<flui_platform::transfer::drag::OsDragRequest> {
        if self.state.borrow().closed {
            return None;
        }
        self.delivery.lift(press)
    }

    /// Simulate the window system placing popup `id` or taking it away: the
    /// handler hears `event`, and a popup dismissed is on the screen no more.
    /// A popup the window does not show has nothing to report.
    pub fn simulate_popup(&self, id: PopupId, event: PopupEvent) {
        if !self.state.borrow_mut().popups.report(id, &event) {
            return;
        }
        let mut first = FirstPanic::new();
        self.follow_popup_surfaces(&mut first);
        first.contain(|| self.delivery.dispatch_popup(id, event));
        first.resume();
    }

    /// Move this window to display `id`, as the user dragging it onto another
    /// monitor does. Fires the handler's `state_changed` when the snapshot differs; a
    /// closed window ignores the report.
    ///
    /// # Errors
    /// [`UnknownDisplay`] when the platform holds no display with this id (or
    /// is gone); the window stays where it was.
    pub fn simulate_move_to(&self, id: DisplayId) -> Result<(), UnknownDisplay> {
        let known = self
            .platform_state
            .upgrade()
            .is_some_and(|platform| platform.borrow_mut().holds_display(id));
        if !known {
            return Err(UnknownDisplay { display: id });
        }
        {
            let mut state = self.state.borrow_mut();
            if state.closed {
                return Ok(());
            }
            state.display = Some(id);
        }
        self.publish_state();
        Ok(())
    }

    /// Simulate a GPU-surface availability change for testing.
    /// Delivers to the window handler's `surface_changed`.
    ///
    /// No backend in this workspace emits this signal but Android, so this is
    /// the only way a host-run test can drive the seam the released-surface
    /// path hangs off: [`SurfaceChange::Release`] asks the handler to release
    /// its surface, [`SurfaceChange::Rebuild`] to build one again.
    pub fn simulate_surface_change(&self, change: SurfaceChange) {
        self.delivery.dispatch_surface_change(change);
    }

    /// Simulate close request for testing.
    /// Fires the handler's `close_requested`, then `closed` if it closes, then (real,
    /// production behavior — not a test-only shortcut) removes this window
    /// from the platform's tracking and consults the exit-policy hook if
    /// every tracked window is now gone. See `Self::notify_closed`.
    ///
    /// Raised while one of the handler's methods runs, the request is
    /// answered `false` at once and asked behind it; the window then closes
    /// if the handler grants it.
    pub fn simulate_close(&self) -> bool {
        let later = self.clone();
        let should = self.delivery.dispatch_close_request(move || {
            later.complete_close();
        }) == flui_platform::CloseDecision::Close;
        if should {
            self.complete_close();
        }
        should
    }
}

impl PlatformWindow for HeadlessHostWindow {
    fn id(&self) -> WindowId {
        self.id
    }

    /// No window system, so no gesture geometry: the consumer keeps its own.
    fn gesture_geometry(
        &self,
    ) -> Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError> {
        Ok(None)
    }

    /// The window is revealed when it opens; there is nothing to defer.
    fn reveal_after_first_frame(&self) {}

    fn request_redraw(&self) {
        flui_platform::RedrawRequester::request_redraw(&self.redraw);
    }

    /// Recorded for a test to read ([`Self::timed_frame_requests`]), and
    /// served by none: the headless host keeps no surface while covered
    /// (`occluded_surface`), and its frames come from the test that drives it.
    fn request_frame_at(&self, at: Option<flui_platform::EventTime>) {
        self.state.borrow_mut().timed_frame_requests.push(at);
    }

    fn redraw_requester(&self) -> Arc<dyn flui_platform::RedrawRequester> {
        Arc::new(self.redraw.clone())
    }

    /// No native window exists: the target answers `Unavailable` always and
    /// counts the frames presented into it ([`Self::pre_present_notifies`]).
    fn surface_target(&self) -> Arc<dyn flui_platform::SurfaceTarget> {
        Arc::new(HeadlessSurface {
            presents: Some(Arc::clone(&self.presents)),
            retirement: self.delivery.retirement(),
        })
    }

    // ==================== State and commands (ADR-0237) ====================

    /// A read changes nothing: a snapshot the simulated window system
    /// reported stays the one read, and the model is asked again only after
    /// something invalidated the snapshot (a system wake). A revision such a
    /// read publishes is announced at the owner's turn, not from here.
    fn state(&self) -> WindowState {
        self.source
            .cell
            .read(&self.delivery, sample_of(&self.source, &self.delivery))
    }

    fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
        if self.state.borrow_mut().closed {
            return Err(ApplyError::Closed);
        }
        let command = command.against(&self.window_state.published_capabilities())?;
        if command == WindowCommand::Close {
            // Synchronous, as a same-thread Win32 `DestroyWindow` is: the
            // teardown and `closed` run before this returns.
            self.complete_close();
            return Ok(());
        }
        let display_bounds = match command {
            WindowCommand::SetMode(WindowMode::Maximized | WindowMode::Fullscreen) => {
                self.current_display().map(|display| display.bounds)
            }
            // A position names its display: one the simulated system no
            // longer holds is no place to put the window.
            WindowCommand::SetPosition(at) => {
                if self.display(at.display()).is_none() {
                    return Err(ApplyError::DisplayGone(at.display()));
                }
                None
            }
            _ => None,
        };
        {
            let mut state = self.state.borrow_mut();
            match command {
                WindowCommand::SetTitle(title) => state.title = title,
                WindowCommand::SetPosition(at) => {
                    if state.mode == WindowMode::Normal {
                        state.display = Some(at.display());
                        state.position = at.at();
                    } else if let Some(normal) = state.normal_geometry.as_mut() {
                        normal.position = Some((at.display(), at.at()));
                    }
                }
                WindowCommand::SetSize(size) => {
                    let size = state.clamp_size(size.get(), &self.limits);
                    if state.mode == WindowMode::Normal {
                        state.size = size;
                    } else if let Some(normal) = state.normal_geometry.as_mut() {
                        normal.size = size;
                    }
                }
                WindowCommand::SetConstraints(constraints) => {
                    state.constraints = constraints;
                    if state.mode == WindowMode::Normal {
                        state.size = state.clamp_size(state.size, &self.limits);
                    }
                }
                WindowCommand::SetResizable(resizable) => state.resizable = resizable,
                WindowCommand::SetFrame(frame) => state.frame = frame,
                WindowCommand::SetMode(mode) => {
                    state.enter_mode(mode, &self.limits, display_bounds);
                }
                WindowCommand::Show => {
                    if state.mode == WindowMode::Minimized {
                        state.enter_mode(WindowMode::Normal, &self.limits, None);
                    }
                    state.visible = true;
                    if state.focused {
                        state.attention = None;
                    }
                }
                // A hidden window stands nowhere (`WindowState::successor`),
                // so its grab ends with it, and points the user at nothing.
                WindowCommand::Hide => {
                    state.visible = false;
                    state.popups.leave();
                    state.cursor_grab = CursorGrab::None;
                    state.attention = None;
                }
                WindowCommand::Activate => {
                    state.focused = true;
                    state.attention = None;
                }
                WindowCommand::SetMaterial(material) => {
                    state.material = material;
                    state.materials.push(material);
                }
                // Only a window with the focus takes a grab, as the native
                // window systems grant one.
                WindowCommand::SetCursorGrab(grab) => {
                    state.cursor_grab = if state.focused && state.visible {
                        grab
                    } else {
                        CursorGrab::None
                    };
                }
                WindowCommand::SetLevel(level) => state.level = level,
                WindowCommand::SetResizeIncrements(step) => state.resize_increments = step,
                WindowCommand::SetAspectRatio(ratio) => state.aspect_ratio = ratio,
                WindowCommand::SetIcon(icon) => state.icon = icon,
                WindowCommand::RequestAttention(attention) => {
                    // A hidden window keeps the focus it had, and nobody is in it.
                    let seen = state.focused && state.visible;
                    state.attention = attention.filter(|_| !seen);
                }
                WindowCommand::ExcludeFromCapture(excluded) => {
                    state.excluded_from_capture = excluded;
                }
                WindowCommand::KeepScreenOn(on) => state.screen_on = on,
                WindowCommand::HoldOrientation(orientation) => state.orientation = orientation,
                WindowCommand::MenuBar(menus) => {
                    // No fact of the snapshot.
                    state.menu_bar = menus.map(|menus| *menus);
                    return Ok(());
                }
                WindowCommand::Popup(command) => {
                    // No fact of the snapshot.
                    let on_screen = state.visible && state.mode != WindowMode::Minimized;
                    state.popups.take(command, on_screen);
                    drop(state);
                    let mut first = FirstPanic::new();
                    self.report_left_popups(&mut first);
                    first.resume();
                    return Ok(());
                }
                // `Close` returned above; a command the contract gained
                // before this host learnt it is not carried out, and says so.
                other => return Err(crate::window::state::not_carried_out(&other)),
            }
        }
        self.publish_state();
        Ok(())
    }

    fn set_frame_rate_hint(&self, hint: flui_platform::FrameRateHint) -> Result<(), Unsupported> {
        // The snapshot's lock is taken before the model's, never inside it:
        // a publication holds the snapshot while it reads the model.
        let availability = self.window_state.published_capabilities().frame_rate_hint();
        let mut state = self.state.borrow_mut();
        takes(&state, availability)?;
        state.frame_rate_hints.push(hint);
        Ok(())
    }

    fn mark_unsaved_work(&self, held: bool) {
        self.state.borrow_mut().marks_unsaved_work = held;
    }

    /// Taken while the window's
    /// [`InputCapabilities::honours_input_regions`](flui_platform::input::capabilities::InputCapabilities::honours_input_regions)
    /// says the simulated system honours some kind of region, as it does unless a test said
    /// otherwise; the regions of a kind it does not honour are dropped.
    fn set_input_regions(&self, regions: &[InputRegion]) -> Result<(), Unsupported> {
        let capabilities = self.delivery.input_capabilities();
        let availability = if capabilities.honours_input_regions() {
            flui_platform::Availability::Native
        } else {
            flui_platform::Availability::Unavailable
        };
        let (scale, display) = {
            let state = self.state.borrow_mut();
            takes(&state, availability)?;
            (state.scale_factor, state.display)
        };
        let regions: Vec<InputRegion> = regions
            .iter()
            .filter(|region| capabilities.input_region(region.kind()).is_available())
            .copied()
            .collect();
        let regions = regions.as_slice();
        let mut recorded = self.input_regions.borrow_mut();
        let RecordedInputRegions {
            projection,
            updates,
        } = &mut *recorded;
        if let Some(sent) = projection.update(regions, scale, display) {
            updates.push(sent.to_vec());
        }
        Ok(())
    }

    fn text_input(&self) -> Option<Rc<dyn PlatformTextInput>> {
        self.facets
            .text
            .window_text_input()
            .and_then(WindowTextInput::ime)
    }

    fn haptics(&self) -> Option<Rc<dyn PlatformHaptics>> {
        Some(Rc::clone(&self.facets.haptics))
    }

    fn drag_source(&self) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
        self.drag.clone()
    }

    fn window_at(&self, position: Point<f64>) -> flui_platform::WindowAt {
        use flui_platform::WindowAt;
        let Some(tracked) = self.windows.upgrade() else {
            return WindowAt::Unknown;
        };
        // The set's lock is released before any window's is taken.
        let windows = {
            let desktop = tracked.desktop.borrow_mut();
            if !desktop.placement {
                return WindowAt::Unknown;
            }
            desktop.windows.clone()
        };
        // A window on no display has no place on the desktop.
        let Some(frame) = self.current_display().as_ref().map(DesktopFrame::of) else {
            return WindowAt::Unknown;
        };
        // No frame: a window's outer top-left is where its content starts.
        let origin = self.state.borrow_mut().position;
        let desktop = frame.desktop(Point::new(origin.x + position.x, origin.y + position.y));
        if !(desktop.x.is_finite() && desktop.y.is_finite()) {
            return WindowAt::Outside;
        }
        windows
            .iter()
            .rev()
            .find_map(|window| {
                let frame = window.current_display().as_ref().map(DesktopFrame::of)?;
                let state = window.state.borrow_mut();
                let (origin, size) = (state.position, state.size);
                let at = frame.on_display(desktop);
                let local = Point::new(at.x - origin.x, at.y - origin.y);
                let inside =
                    (0.0..size.width).contains(&local.x) && (0.0..size.height).contains(&local.y);
                let shown = state.visible
                    && !state.closed
                    && state.mode != WindowMode::Minimized
                    && !state.occluded;
                (shown && inside).then_some(WindowAt::Window {
                    window: window.id,
                    position: local,
                })
            })
            .unwrap_or(WindowAt::Outside)
    }

    fn system_chrome(&self) -> Option<Rc<dyn flui_platform::PlatformSystemChrome>> {
        Some(Rc::clone(&self.facets.chrome))
    }

    fn system_navigation(&self) -> Option<Rc<dyn flui_platform::PlatformSystemNavigation>> {
        Some(Rc::clone(&self.system_navigation) as Rc<dyn flui_platform::PlatformSystemNavigation>)
    }

    // ==================== Control Methods ====================

    /// Shows any cursor; an image only while the simulated window system's
    /// capabilities take one, as a native host answers.
    fn set_cursor(&self, cursor: &Cursor) -> Result<(), CursorError> {
        let mut state = self.state.borrow_mut();
        if matches!(cursor, Cursor::Image(_)) && !state.capabilities.cursor_image().is_available() {
            return Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into());
        }
        cursor.clone_into(&mut state.cursor);
        Ok(())
    }
}

impl crate::host_window::CoreHostWindow for HeadlessHostWindow {
    fn window_delivery(&self) -> &WindowDelivery {
        &self.delivery
    }
}

impl HostWindow for HeadlessHostWindow {
    /// The headless host composites nothing a covering could leave behind.
    fn occluded_surface(&self) -> flui_platform::OccludedSurface {
        flui_platform::OccludedSurface::Discarded
    }

    fn set_uncovered_color(&self, color: flui_painting::styling::OpaqueColor) {
        self.state.borrow_mut().uncovered_color = Some(color);
    }

    fn accessibility(&self) -> Option<Rc<dyn flui_semantics::platform::PlatformAccessibility>> {
        Some(Rc::clone(&self.facets.accessibility) as _)
    }

    fn capture_text_sizing(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        self.facets.text.capture_sizing()
    }

    /// The host a test made the platform pull-model with, else what the text
    /// position hands out.
    fn text_store_host(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Option<Rc<dyn TextStoreHost>> {
        self.text_store_host.as_ref().map_or_else(
            || {
                self.facets
                    .text
                    .window_text_input()
                    .and_then(WindowTextInput::store_host)
            },
            |factory| Some(factory()),
        )
    }
}

/// The system chrome of a [`HeadlessHostWindow`]: records the overlay styles delivered through
/// [`PlatformWindow::system_chrome`], in delivery order.
#[derive(Default)]
pub struct HeadlessSystemChrome {
    styles: RefCell<
        Vec<(
            flui_platform::SystemBar,
            Option<flui_platform::SystemUiOverlayStyle>,
        )>,
    >,
}

impl HeadlessSystemChrome {
    /// Every delivered overlay style with its bar, in delivery order; `None` where the content
    /// stopped naming one.
    #[must_use]
    pub fn styles(
        &self,
    ) -> Vec<(
        flui_platform::SystemBar,
        Option<flui_platform::SystemUiOverlayStyle>,
    )> {
        self.styles.borrow().clone()
    }
}

impl std::fmt::Debug for HeadlessSystemChrome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessSystemChrome")
            .field("styles", &*self.styles.borrow())
            .finish()
    }
}

impl flui_platform::PlatformSystemChrome for HeadlessSystemChrome {
    fn set_overlay_style(
        &self,
        bar: flui_platform::SystemBar,
        style: Option<flui_platform::SystemUiOverlayStyle>,
    ) {
        self.styles.borrow_mut().push((bar, style));
    }
}

/// Each headless window records its own overlay styles.
impl host::Chrome<()> for HeadlessSystemChrome {
    fn for_window((): &()) -> Rc<dyn flui_platform::PlatformSystemChrome> {
        Rc::new(Self::default())
    }
}

#[cfg(all(test, feature = "scripted"))]
mod owner_tests {
    use std::rc::Rc;

    use flui_platform::{
        CloseDecision, DispatchEventResult, FrameRequest, FrameRequestOutcome, PlatformInput,
        SurfaceChange, WindowHandler, WindowOptions,
    };

    use crate::Platform;
    use crate::testing::HeadlessPlatform;

    struct NoopHandler;
    impl WindowHandler for NoopHandler {
        fn input(&self, _: PlatformInput) -> DispatchEventResult {
            DispatchEventResult::default()
        }
        fn state_changed(&self) {}
        fn frame_requested(&self, _: FrameRequest) -> FrameRequestOutcome {
            FrameRequestOutcome::Declined
        }
        fn close_requested(&self) -> CloseDecision {
            CloseDecision::Close
        }
        fn closed(&self) {}
        fn surface_changed(&self, _: SurfaceChange) {}
        fn back_requested(&self) {}
        fn location_requested(&self, _: String) {}
        fn back_gesture(&self, _: flui_platform::BackGestureEvent) {}

        fn native_view(
            &self,
            _: flui_foundation::NativeViewId,
            _: flui_platform::native_view::NativeViewEvent,
        ) {
        }
        fn menu_bar(&self, _: flui_platform::menu::MenuBarEvent) {}
        fn is_menu_entry_enabled(&self, _: flui_platform::menu::MenuEntryId) -> bool {
            false
        }
        fn lift(
            &self,
            _: flui_foundation::PressId,
        ) -> Option<flui_platform::transfer::drag::OsDragRequest> {
            None
        }

        fn popup_input(
            &self,
            _: flui_foundation::PopupId,
            _: flui_platform::PlatformInput,
        ) -> flui_platform::DispatchEventResult {
            flui_platform::DispatchEventResult::default()
        }
        fn popup(&self, _: flui_foundation::PopupId, _: flui_platform::popup::PopupEvent) {}
        fn popup_surface_changed(
            &self,
            _: flui_foundation::PopupId,
            _: flui_platform::popup::PopupSurfaceChange,
        ) {
        }
    }

    #[test]
    fn owned_window_records_live_owner_and_clears_closed_owner() {
        let platform = HeadlessPlatform::new();
        let parent = platform
            .open_window(WindowOptions::default(), Rc::new(NoopHandler))
            .expect("parent opens");
        let child = platform
            .open_window(
                WindowOptions::default().owner(Some(parent.id())),
                Rc::new(NoopHandler),
            )
            .expect("owned child opens");
        let child_host = platform
            .open_windows()
            .get(child.id())
            .expect("child is tracked");
        assert_eq!(child_host.owner(), Some(parent.id()));

        let parent_host = platform
            .open_windows()
            .get(parent.id())
            .expect("parent is tracked");
        parent_host.simulate_close();

        let orphan = platform
            .open_window(
                WindowOptions::default().owner(Some(parent.id())),
                Rc::new(NoopHandler),
            )
            .expect("window naming a closed owner still opens unowned");
        let orphan_host = platform
            .open_windows()
            .get(orphan.id())
            .expect("orphan is tracked");
        assert_eq!(orphan_host.owner(), None);
    }
}
