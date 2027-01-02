//! The windows of a Win32 platform: [`WindowSet`], which the loop asks for
//! the deadline redraws and the modal paints, the window position that opens
//! them into it, and where a window opens and returns to (its placement).

use std::rc::Rc;

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size};
use web_time::Instant;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::UpdateWindow,
    UI::WindowsAndMessaging::{GetWindowPlacement, IsWindowVisible, WINDOWPLACEMENT},
};

use flui_platform::{
    CapabilityAbsence, PlatformWindow, Unsupported, WindowCapabilities, WindowHandler, WindowId,
    WindowIdMint, WindowOptions, WindowPosition,
};

use super::frame_timing::{DisplayAdapter, presentation_absence};
use super::material::{self, SystemBackdrop};
use super::proc::{WindowRef, to_screen, with_window_context_checked};
use super::window::{WindowsWindow, window_capabilities};
use crate::host::WindowPositions;
use crate::host_window::{HostWindow, delivery_of};
use crate::owner::OpenWindowError;
use crate::owner::OpenWindows;
use crate::owner::frame_hold::FrameHold;
use crate::owner::panic_boundary::contain_owner_callback;
use crate::owner::window_roster::WindowRoster;
use crate::owner::windows::imports::Win32Dpi;
use crate::owner::windows::room::HeldPaint;
use crate::owner::windows::{ClassWindows, WindowsLoop};
use crate::version::gate::Since;
use crate::version::gate::windows::WindowsBuild;
use crate::window::desktop::DisplayFrame;
use crate::window::state::device_extent;

/// The windows of FLUI's class the platform tracks, by id, and what
/// every one of them opens with. The owner's message-only windows are never
/// in it.
///
/// The host builds it and hands it to the loop, which holds it as
/// [`ClassWindows`]; each window's context and wrapper keep it too, to leave
/// it when the window closes. Public where it is defined, as the host's table
/// names it, and nameable only inside the crate.
pub struct WindowSet {
    /// The windows, which only the owner thread holds (ADR-0327 §5).
    open: WindowRoster<WindowsWindow>,
    /// Issues the id of every window the set opens, never one twice: Win32
    /// recycles HWND values, so a handle is never an id.
    ids: WindowIdMint,
    /// What every window hands out of the window-level positions.
    pub(super) positions: WindowPositions<WindowRef>,
    /// Whether the build the platform runs on draws a material behind a
    /// window, read once with the platform.
    pub(super) material: Result<Since<SystemBackdrop>, Unsupported>,
    /// Build-gated Win32 DPI entry points resolved for this platform's build.
    pub(crate) dpi: Win32Dpi,
    /// Shared DirectComposition worker multiplexing all window and popup trees of this set.
    pub(crate) layers: std::sync::Arc<super::layers::LayerComposer>,
    /// Windows 11 Dynamic Refresh Rate boost controller shared across this set's windows.
    pub(super) boost: super::compositor_boost::CompositorBoostController,
    /// Application identifier stamped onto unpackaged top-level windows, when given at host start.
    pub(super) app_id: Option<flui_foundation::AppId>,
    /// Why the machine's display tells no window when its frames reached the
    /// screen, read once with the platform; `None` where it tells.
    presentation: Option<CapabilityAbsence>,
    /// Whether the last system DPI a window opened at was refused, so a run
    /// of refusals is reported once.
    pub(super) system_scale_streak: std::cell::Cell<crate::display::scale::ScaleStreak>,
}

/// The machine's DXGI adapters, each with the number of its outputs the
/// desktop is on; none where DXGI cannot be asked.
fn display_adapters() -> Vec<DisplayAdapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    // SAFETY: a plain factory creation, no arguments.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    // DXGI lists adapters from 0 until `DXGI_ERROR_NOT_FOUND`, and outputs of
    // each the same way.
    // SAFETY: each call takes an index and returns an owned COM interface.
    (0..)
        .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
        .filter_map(|adapter| {
            // SAFETY: a read of the live adapter's description, returned by
            // value.
            let description = unsafe { adapter.GetDesc1() }.ok()?;
            let desktop_outputs = (0..)
                // SAFETY: as above, an index into the live adapter's outputs.
                .map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok())
                .filter(|output| {
                    // SAFETY: a read of the live output's description, returned
                    // by value.
                    unsafe { output.GetDesc() }.is_ok_and(|d| d.AttachedToDesktop.as_bool())
                })
                .count();
            Some(DisplayAdapter {
                vendor_id: description.VendorId,
                device_id: description.DeviceId,
                desktop_outputs: u32::try_from(desktop_outputs).unwrap_or(u32::MAX),
            })
        })
        .collect::<Vec<DisplayAdapter>>()
}

impl WindowSet {
    /// No window yet; every window hands out `positions` and draws a material
    /// as `build` allows.
    #[cfg(test)]
    pub(crate) fn new(positions: WindowPositions<WindowRef>, build: WindowsBuild) -> Self {
        Self::new_for(positions, build, None)
    }

    /// No window yet; every window hands out `positions`, draws a material as
    /// `build` allows, and stamps `app_id` when unpackaged.
    pub(crate) fn new_for(
        positions: WindowPositions<WindowRef>,
        build: WindowsBuild,
        app_id: Option<flui_foundation::AppId>,
    ) -> Self {
        Self {
            open: WindowRoster::default(),
            ids: WindowIdMint::new(),
            positions,
            material: material::gate(build),
            dpi: Win32Dpi::for_build(build),
            layers: super::layers::LayerComposer::new(),
            boost: super::compositor_boost::CompositorBoostController::for_build(build),
            app_id,
            presentation: presentation_absence(&display_adapters()),
            system_scale_streak: std::cell::Cell::default(),
        }
    }

    /// What every window of this platform honours and observes.
    pub(super) const fn capabilities(&self) -> WindowCapabilities {
        window_capabilities(&self.material, self.presentation)
    }

    /// Stops tracking the window `id`: the wrapper the set held, which its
    /// caller drops, and whether no window is left.
    pub(crate) fn remove(&self, id: WindowId) -> Option<(Rc<WindowsWindow>, bool)> {
        let window = self.open.remove(id)?;
        Some((window, self.open.is_empty()))
    }

    /// The handle of every open window.
    pub(super) fn handles(&self) -> Vec<HWND> {
        self.open.walk().map(|window| window.hwnd()).collect()
    }

    /// The live native `HWND` of `id`, if it is currently open in this set.
    pub(super) fn hwnd_of(&self, id: WindowId) -> Option<HWND> {
        self.open.get(id).map(|window| window.hwnd())
    }
}

impl std::fmt::Debug for WindowSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowSet")
            .field("open", &self.open)
            .field("ids", &self.ids)
            .field("positions", &self.positions)
            .field("material", &self.material)
            .field("dpi", &self.dpi)
            .field("layers", &self.layers)
            .field("boost", &self.boost)
            .field("app_id", &self.app_id)
            .field("presentation", &self.presentation)
            .field("system_scale_streak", &self.system_scale_streak.get())
            .finish()
    }
}

impl OpenWindows for WindowSet {
    /// A set no window was ever stored into is empty.
    fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}

impl ClassWindows for WindowSet {
    /// The main loop's delivery of a wake deadline, and the modal drag
    /// loop's.
    fn redraw_for_deadline(&self) {
        for window in self.open.walk() {
            let _ = with_window_context_checked(window.hwnd(), "deadline redraw", |context| {
                if context.identity != window.identity {
                    return;
                }
                // SAFETY: a query of the live HWND this context belongs to,
                // on its creating thread.
                let shown = unsafe { IsWindowVisible(window.hwnd()) }.as_bool();
                if context.mode.get().is_minimized() || !shown {
                    // WM_PAINT skips a minimized window's frame request,
                    // Windows rarely paints one at all, and never paints a
                    // hidden one, so an invalidation would strand the
                    // delivered deadline until unrelated input. Request the
                    // frame directly instead: its frame services timers and
                    // gestures for a window nothing can see.
                    context.request_frame();
                } else {
                    PlatformWindow::request_redraw(window.as_ref());
                }
            });
        }
    }

    fn paint_invalid(&self) {
        for window in self.open.walk() {
            // SAFETY: a window this thread created; a handle closed by an
            // earlier paint fails the call harmlessly. Nothing is borrowed.
            let _ = unsafe { UpdateWindow(window.hwnd()) };
        }
    }

    fn paint_without_room(&self, hwnd: HWND) -> Option<HeldPaint> {
        let window = self.open.find(|window| window.hwnd() == hwnd)?;
        WindowRef::new(hwnd, window.identity)
            .with_context("paint without room", |context| {
                context.paint_without_room(hwnd, Instant::now())
            })
            .flatten()
    }

    fn first_frame_hold(&self, held: &[HeldPaint]) -> Option<FrameHold> {
        self.open
            .walk()
            .map(|window| {
                held.iter()
                    .find(|paint| paint.window() == window.hwnd())
                    .map_or(FrameHold::Free, |paint| FrameHold::Until(paint.until()))
            })
            .min()
    }

    fn boost_idle_deadline(&self, now: Instant) -> Option<Instant> {
        self.boost.on_idle(now);
        self.boost.idle_deadline()
    }

    /// A window holds its set, so the set lets go of its windows here or never. Every handler
    /// goes before the first window does: a closing window hands the activation to the next.
    fn release(&self) {
        for window in self.open.walk() {
            contain_owner_callback(move || delivery_of(window.as_ref()).clear());
        }
        for window in self.open.walk() {
            contain_owner_callback(move || window.close_window());
        }
    }

    fn dpi(&self) -> Win32Dpi {
        self.dpi.clone()
    }

    #[cfg(feature = "single-instance")]
    fn shows_any(&self) -> bool {
        self.open.find(shown).is_some()
    }

    #[cfg(feature = "single-instance")]
    fn activate_forwarded(&self) {
        if let Some(window) = self.front_shown() {
            window.activate_forwarded();
        }
    }
}

/// Whether `window` is on the screen, wherever it stands among the others.
#[cfg(feature = "single-instance")]
fn shown(window: &WindowsWindow) -> bool {
    // SAFETY: a query of a handle, which one closed meanwhile answers false.
    unsafe { IsWindowVisible(window.hwnd()) }.as_bool()
}

impl WindowSet {
    /// How many top-level windows the walk down the screen's order looks at
    /// for one of the set's before it takes any shown one.
    #[cfg(feature = "single-instance")]
    const FRONT_WALK: usize = 4096;

    /// The shown window of the set highest in the order of the windows on the
    /// screen (the one activated last comes to the top), else any shown one.
    #[cfg(feature = "single-instance")]
    fn front_shown(&self) -> Option<Rc<WindowsWindow>> {
        use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, GetTopWindow, GetWindow};

        // SAFETY: `GetTopWindow` and `GetWindow` read the order of the
        // desktop's windows and dereference nothing of ours; a handle that
        // closed during the walk ends it with an error.
        let mut next = unsafe { GetTopWindow(None) }.ok();
        for _ in 0..Self::FRONT_WALK {
            let Some(hwnd) = next else {
                break;
            };
            let found = self
                .open
                .find(|window| window.hwnd() == hwnd && shown(window));
            if found.is_some() {
                return found;
            }
            // SAFETY: as above.
            next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
        }
        self.open.find(shown)
    }
}

impl crate::host::Window<WindowsLoop> for WindowsWindow {
    type Shared = WindowSet;
    /// A window by its handle and the identity of its context.
    type Ref = WindowRef;

    fn open(
        owner: &WindowsLoop,
        windows: &Rc<WindowSet>,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        if !owner.owner_control.signal.accepting() {
            return Err(OpenWindowError::OwnerGone {
                rejected: Some(Box::new(options)),
            });
        }
        // The loop is neither `Send` nor `Sync`, so this is its owner thread;
        // the owner's state is refused only once the platform has shut down.
        let shares = owner
            .owner_control
            .shares("open_window")
            .map_err(|reason| OpenWindowError::Backend {
                message: format!("the platform has shut down ({reason:?})"),
            })?;
        tracing::debug!("a window is opening");

        // Refused before an id is taken, for what a command is refused for.
        options.geometry()?;
        let window_id = windows.ids.next()?;
        let window = WindowsWindow::try_new(
            window_id,
            options,
            handler,
            Rc::clone(windows),
            shares,
            Rc::clone(&owner.apartment),
            Rc::clone(&owner.drag),
        )?;
        windows
            .open
            .add(window_id, Rc::clone(&window))
            .map_err(drop)
            .expect("BUG: a window's id is minted once");
        Ok(window)
    }

    fn capabilities(_: &WindowsLoop, windows: &WindowSet) -> WindowCapabilities {
        windows.capabilities()
    }

    fn frame_inset(
        _: &WindowsLoop,
        windows: &WindowSet,
        scale_factor: DevicePixelRatio,
    ) -> Size<f64> {
        // The outer size of no content: Win32 measures a style's frame with
        // no window to measure.
        match outer_size(
            &windows.dpi,
            super::proc::frame_style(true, true),
            0,
            dpi_at(scale_factor),
            (0, 0),
            false,
        ) {
            Ok((width, height)) => Size::new(
                scale_factor.to_logical(f64::from(width)),
                scale_factor.to_logical(f64::from(height)),
            ),
            Err(error) => {
                tracing::debug!(%error, "Win32 does not measure a window's frame");
                Size::new(0.0, 0.0)
            }
        }
    }

    /// Win32's display handle, which carries no pointer.
    fn display_connection(
        _: &WindowsLoop,
        _: &WindowSet,
    ) -> std::sync::Arc<dyn flui_platform::DisplayConnection> {
        std::sync::Arc::new(crate::display_connection::PointerlessDisplay::Windows)
    }

    /// A wait that serves the messages a raster thread's DXGI calls send to
    /// the windows' thread (ADR-0305 §9); none when the system refused its
    /// event, which is logged.
    fn owner_wait(
        _: &WindowsLoop,
        _: &WindowSet,
    ) -> Option<std::sync::Arc<dyn flui_platform::OwnerWait>> {
        super::sent_messages::SentMessageWait::try_new()
            .map(|wait| std::sync::Arc::new(wait) as std::sync::Arc<dyn flui_platform::OwnerWait>)
    }
}

/// DPI constants
pub(crate) const USER_DEFAULT_SCREEN_DPI: u32 = 96;

/// The largest device coordinate or extent a window command may name. It
/// leaves room below `i32::MAX` for the frame `AdjustWindowRectExForDpi` adds
/// and for an origin plus a size.
pub(crate) const DEVICE_COORDINATE_LIMIT: i32 = 0x3FFF_0000;

/// The desktop pixel position `at` on `frame` names, as a Win32 coordinate:
/// `None` past [`DEVICE_COORDINATE_LIMIT`] either way, which a command is
/// refused for and an opening places nothing at.
pub(crate) fn desktop_point(frame: DisplayFrame, at: Point<f64>) -> Option<(i32, i32)> {
    let pixel = frame.to_desktop(at)?;
    let within = |coordinate: i32| {
        (-DEVICE_COORDINATE_LIMIT..=DEVICE_COORDINATE_LIMIT).contains(&coordinate)
    };
    (within(pixel.x) && within(pixel.y)).then_some((pixel.x, pixel.y))
}

/// Convert logical pixels to device pixels, or `None` when the result is not
/// a finite device value within [`DEVICE_COORDINATE_LIMIT`]: geometry Win32
/// would otherwise receive saturated.
#[inline]
pub(crate) fn checked_logical_to_device(logical: f64, scale_factor: f64) -> Option<i32> {
    let device = (logical * scale_factor).round();
    let limit = f64::from(DEVICE_COORDINATE_LIMIT);
    (device.is_finite() && (-limit..=limit).contains(&device)).then_some(device as i32)
}

/// The window's placement: its show state and the rectangles it returns to.
pub(crate) fn placement_of(hwnd: HWND) -> windows::core::Result<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: `placement` is a stack local with `length` set; a stale `hwnd`
    // only makes the call fail.
    unsafe { GetWindowPlacement(hwnd, &raw mut placement) }?;
    Ok(placement)
}

/// How far the work area of `hwnd`'s monitor starts from the monitor's own
/// origin, in device pixels: a taskbar on the top or left edge moves it.
/// `WINDOWPLACEMENT::rcNormalPosition` is measured from the work area, screen
/// coordinates from the monitor.
pub(crate) fn workspace_origin(hwnd: HWND) -> (i32, i32) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };

    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a stack local with `cbSize` set; a stale `hwnd` makes
    // the monitor lookup fall back to the nearest monitor and never faults.
    let found = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &raw mut info).as_bool()
    };
    if found {
        (
            info.rcWork.left - info.rcMonitor.left,
            info.rcWork.top - info.rcMonitor.top,
        )
    } else {
        (0, 0)
    }
}

/// The outer rectangle `hwnd` returns to from a maximized or minimized state
/// (`rcNormalPosition`), in device pixels of the virtual screen. Unlike
/// `GetWindowRect` it is the normal rectangle whatever state the window is in
/// now.
pub(crate) fn restore_rectangle(hwnd: HWND) -> Option<Bounds<i32>> {
    let placement = placement_of(hwnd).ok()?;
    let screen = to_screen(placement.rcNormalPosition, workspace_origin(hwnd));
    Some(Bounds {
        origin: Point::new(screen.left, screen.top),
        size: Size::new(screen.right - screen.left, screen.bottom - screen.top),
    })
}

/// Where Win32 is asked to put a window that opens, in physical pixels of the
/// virtual screen.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenSpot {
    /// The scale the sizes were computed at: the target display's, else the
    /// system's.
    pub(crate) scale: f64,
    /// The outer size the window is created with.
    pub(crate) outer: (i32, i32),
    /// The outer top-left; `None` leaves the place to the system.
    pub(crate) origin: Option<(i32, i32)>,
}

/// The DPI of a display `ratio` device pixels per logical pixel.
pub(crate) fn dpi_at(ratio: DevicePixelRatio) -> u32 {
    ((ratio.get() * f64::from(USER_DEFAULT_SCREEN_DPI)).round() as u32).max(1)
}

/// Turn the checked numbers of an opening window (`opening`, from
/// `WindowOptions::geometry`) into physical pixels.
///
/// `opening.content` is the content size, so `outer_of` (the window frame at a
/// DPI) turns it into the outer size, at the scale of the display the window
/// opens on: the one its position names, else the system's (`system_scale`).
/// The position converts through its display's origin and scale in `desktop`
/// ([`DisplayFrame`]); a position on a display `desktop` no longer holds, or
/// one past what a Win32 coordinate holds, places nothing, and the system
/// places the window.
pub(crate) fn open_spot(
    opening: &flui_platform::OpeningGeometry,
    desktop: &flui_platform::DisplaySnapshot,
    system_scale: DevicePixelRatio,
    outer_of: impl Fn(u32, (i32, i32)) -> (i32, i32),
) -> OpenSpot {
    let frame_of = |position: WindowPosition| DisplayFrame::find(desktop, position.display());
    let target = opening.position.and_then(frame_of);
    let ratio = target.map_or(system_scale, DisplayFrame::scale);
    let scale = ratio.get();
    let dpi = dpi_at(ratio);
    // The hosts' one extent rule; a side that is no size stays none.
    let extent = |logical: f64| device_extent(logical, ratio).map_or(0, u32::cast_signed);
    let content = (
        extent(opening.content.width()),
        extent(opening.content.height()),
    );
    let outer = outer_of(dpi, content);
    let place = |at: WindowPosition| desktop_point(frame_of(at)?, at.at());
    let origin = opening.position.and_then(place);
    OpenSpot {
        scale,
        outer,
        origin,
    }
}

/// The outer size, in physical pixels, of a window of `style` that has a
/// content area of `content` at `dpi`: the content plus its title bar and
/// borders (`AdjustWindowRectExForDpi`), measured for the style given and not
/// for the window's current rectangle, which a maximized or minimized window
/// does not keep. A window whose application draws its title bar
/// (`app_title_bar`) has neither caption nor top border above its content
/// (`chrome::outer_extent`).
pub(crate) fn outer_size(
    dpi_api: &Win32Dpi,
    style: u32,
    ex_style: u32,
    dpi: u32,
    content: (i32, i32),
    app_title_bar: bool,
) -> windows::core::Result<(i32, i32)> {
    use windows::Win32::UI::WindowsAndMessaging::{WINDOW_EX_STYLE, WINDOW_STYLE};

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: content.0,
        bottom: content.1,
    };
    dpi_api.adjust_window_rect(
        &mut rect,
        WINDOW_STYLE(style),
        false,
        WINDOW_EX_STYLE(ex_style),
        dpi,
    )?;
    let rect = super::chrome::outer_extent(
        super::chrome::Edges {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        },
        app_title_bar,
    );
    rect.right
        .checked_sub(rect.left)
        .zip(rect.bottom.checked_sub(rect.top))
        .ok_or_else(|| windows::Win32::Foundation::E_INVALIDARG.into())
}
