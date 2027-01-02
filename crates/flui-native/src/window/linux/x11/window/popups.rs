//! A window's popups on surfaces of their own (ADR-0536 §5, §8, §9): each an override-redirect
//! window at the place the frame gave its page, which no window manager moves or frames.
//!
//! When each opens, moves and goes is the rule of every host that places popups itself
//! (`window::popups`). A menu a press opened holds the pointer and the keyboard
//! (`LoopInput::popup_opened`).

use std::cell::Cell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point};
use flui_foundation::panic::FirstPanic;
use flui_platform::popup::{PopupCommand, PopupDismissal, PopupShow};
use flui_platform::{CursorGrab, SurfaceTarget, WindowMode};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, WindowHandle,
    XcbWindowHandle,
};
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::cookie::VoidCookie;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, AtomEnum, ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateWindowAux, Gravity, PropMode, Rectangle, VisualClass, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

use super::X11Window;
use crate::owner::linux::x11::{DriverConnection, LoopPopup, X11Connection};
use crate::owner::window_delivery::{Retirement, WindowDelivery};
use crate::window::popups::{self, PopupHost, PopupPosition};

pub(crate) type Popups = popups::Popups<HeldPopup>;

/// A popup the server has, as its window holds it.
#[derive(Clone)]
pub(crate) struct HeldPopup {
    window: Arc<PopupWindow>,
    /// Set by the input, which took the popup away.
    taken_away: Rc<Cell<Option<PopupDismissal>>>,
}

impl X11Window {
    pub(super) fn ask_popup(&self, command: PopupCommand) {
        popups::ask(self, command);
        if let Err(error) = self.doorbell.ring() {
            tracing::error!(%error, "a popup could not wake the X11 loop");
        }
    }

    /// The turn read the window: its popups follow it.
    pub(super) fn settle_popups(&self) {
        let mut failure = FirstPanic::new();
        popups::settle(self, &mut failure);
        if self.popups.is_shown() {
            self.owe_popups();
        }
        if let Err(error) = self.xcb().flush() {
            failure.contain(|| tracing::debug!(%error, "cannot show an X11 window's popups"));
        }
        failure.resume();
    }

    pub(super) fn take_popups(&self, failure: &mut FirstPanic) {
        popups::take_all(self, failure);
    }

    /// The visual a popup of the window is made with: its own, with an alpha channel, only where a
    /// compositing manager blends the popup.
    fn popup_visual(&self) -> Option<xproto::Visualid> {
        (self.support().composited)
            .then(|| argb_visual(&self.connection))
            .flatten()
    }
}

impl PopupHost for X11Window {
    type Native = HeldPopup;

    fn popups(&self) -> &Popups {
        &self.popups
    }

    fn delivery(&self) -> &WindowDelivery {
        &self.delivery
    }

    fn is_on_screen(&self) -> bool {
        let record = self.record.borrow();
        // A window manager may keep a minimized window mapped.
        let minimized = record.mode == WindowMode::Minimized;
        !self.closed.get() && self.mapped.get() && record.viewable && !minimized
    }

    fn is_closed(&self) -> bool {
        self.closed.get()
    }

    /// The loop brings the popups up to date at the turn's read.
    fn owe_popups(&self) {
        if let Some(windows) = self.windows.upgrade() {
            windows.popups_owed.set(true);
        }
    }

    fn content(&self) -> Option<(Point<i32>, DevicePixelRatio)> {
        let record = self.record.borrow();
        Some((record.bounds?.content().origin, record.scale))
    }

    fn blends_popups(&self) -> bool {
        self.popup_visual().is_some()
    }

    fn open_popup(&self, show: &PopupShow, position: PopupPosition) -> Option<(HeldPopup, bool)> {
        let place = place_of(position)?;
        let native = PopupWindow::open(self, self.popup_visual(), place, position.page).ok()?;
        let taken_away = Rc::new(Cell::new(None));
        let heard = LoopPopup {
            window: self.window_ref(),
            id: show.id,
            xid: native.xid.get(),
            page: position.page,
            taken_away: Rc::clone(&taken_away),
        };
        // The menu ends the hold of the pointer a window has, this one or another.
        let windows = self.windows.upgrade();
        let holder = windows.as_ref().and_then(|windows| {
            let holds = |window: &X11Window| self.input.pointer_grab(window.window_ref());
            (windows.roster.walk()).find(|window| holds(window) != CursorGrab::None)
        });
        let stays = self.input.popup_opened(heard, show.opened_by).is_ok();
        if let Some(holder) = holder {
            // The next turn reads that window again.
            holder.mark_stale();
            let _: Result<(), crate::PlatformError> = self.doorbell.ring();
        }
        self.drag.popup_opened(native.xid.get(), self.window_ref());
        let window = Arc::new(native);
        Some((HeldPopup { window, taken_away }, stays))
    }

    fn move_popup(&self, popup: &HeldPopup, position: PopupPosition) -> bool {
        let Some(place) = place_of(position) else {
            return false;
        };
        popup.window.place(place, position.page);
        let xid = popup.window.xid.get();
        self.input.popup_placed(xid, position.page);
        true
    }

    fn taken_away(&self, popup: &HeldPopup) -> Option<PopupDismissal> {
        popup.taken_away.get()
    }

    fn popup_target(&self, popup: &HeldPopup) -> Arc<dyn SurfaceTarget> {
        Arc::new(PopupTarget {
            native: Arc::clone(&popup.window),
            retirement: self.delivery.retirement(),
        })
    }

    fn hide_popup(&self, popup: &HeldPopup, failure: &mut FirstPanic) {
        failure.contain(|| self.input.popup_closed(popup.window.xid.get()));
        failure.contain(|| self.drag.popup_closed(popup.window.xid.get()));
        popup.window.unmap();
    }

    fn release_popup(&self, popup: HeldPopup) {
        popup.window.gone.store(true, Ordering::Release);
    }
}

/// Where the X window of a popup is on the root window, and its size.
type Place = ((i16, i16), (u16, u16));

/// The place of `position`; `None` past the numbers X11 holds.
fn place_of(position: PopupPosition) -> Option<Place> {
    let Bounds { origin, size } = position.surface;
    let at = (origin.x.try_into().ok()?, origin.y.try_into().ok()?);
    Some((
        at,
        (size.width.try_into().ok()?, size.height.try_into().ok()?),
    ))
}

/// The screen's visual with an alpha channel, 8 bits a colour.
fn argb_visual(connection: &X11Connection) -> Option<xproto::Visualid> {
    let mut depths = connection.screen().allowed_depths.iter();
    let depth = depths.find(|depth| depth.depth == 32)?;
    let mut visuals = depth.visuals.iter();
    let visual = visuals.find(|visual| {
        visual.class == VisualClass::TRUE_COLOR
            && (visual.red_mask, visual.green_mask, visual.blue_mask)
                == (0x00ff_0000, 0x0000_ff00, 0x0000_00ff)
    })?;
    Some(visual.visual_id)
}

/// The X window of a popup. It goes with its last holder, which a renderer that keeps the target
/// past the popup is.
struct PopupWindow {
    connection: Arc<X11Connection>,
    /// What a renderer presents it on.
    driver: Arc<DriverConnection>,
    xid: NonZeroU32,
    visual: Option<NonZeroU32>,
    /// The colormap of its own visual, where that is not the root window's.
    colormap: Option<xproto::Colormap>,
    /// The popup was taken away: its handles answer no more.
    gone: AtomicBool,
}

impl PopupWindow {
    /// The popup of `window` at its [`Place`], mapped: the server gives a grab only to a window on
    /// the screen. Until the first frame it shows what is behind it.
    fn open(
        window: &X11Window,
        visual: Option<xproto::Visualid>,
        ((x, y), (width, height)): Place,
        page: Bounds<i32>,
    ) -> Result<Self, ReplyOrIdError> {
        let connection = &window.connection;
        let (xcb, root) = (connection.xcb(), connection.root());
        let colormap = visual
            .map(|visual| -> Result<_, ReplyOrIdError> {
                let colormap = xcb.generate_id()?;
                xcb.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?
                    .ignore_error();
                Ok(colormap)
            })
            .transpose()?;
        let native = Self {
            connection: Arc::clone(connection),
            driver: Arc::clone(&window.driver),
            xid: NonZeroU32::new(xcb.generate_id()?)
                .expect("BUG: the server gives no window the id 0"),
            visual: NonZeroU32::new(visual.unwrap_or(connection.screen().root_visual)),
            colormap,
            gone: AtomicBool::new(false),
        };
        let xid = native.xid.get();
        let look = CreateWindowAux::new()
            .override_redirect(1)
            .bit_gravity(Gravity::NORTH_WEST);
        let look = match colormap {
            // A window of another depth than its parent's names all three.
            Some(colormap) => look.colormap(colormap).border_pixel(0).background_pixel(0),
            None => look.background_pixmap(x11rb::NONE),
        };
        let made = xcb
            .create_window(
                if visual.is_some() {
                    32
                } else {
                    x11rb::COPY_DEPTH_FROM_PARENT
                },
                xid,
                root,
                x,
                y,
                width,
                height,
                0,
                WindowClass::INPUT_OUTPUT,
                visual.unwrap_or(x11rb::COPY_FROM_PARENT),
                &look,
            )
            .map_err(ReplyOrIdError::from)
            .and_then(|cookie| Ok(cookie.check()?));
        made?;
        let atoms = &window.atoms;
        xcb.change_property32(
            PropMode::REPLACE,
            xid,
            atoms.net_wm_window_type,
            AtomEnum::ATOM,
            &[atoms.net_wm_window_type_popup_menu],
        )?
        .ignore_error();
        xcb.change_property32(
            PropMode::REPLACE,
            xid,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[window.xid],
        )?
        .ignore_error();
        native.take_input_on(page);
        xcb.map_window(xid)?.ignore_error();
        Ok(native)
    }

    fn place(&self, ((x, y), (width, height)): Place, page: Bounds<i32>) {
        let place = ConfigureWindowAux::new()
            .x(i32::from(x))
            .y(i32::from(y))
            .width(u32::from(width))
            .height(u32::from(height));
        // What a request fails for, the flush of the turn says.
        let _: Result<(), _> = (self.connection.xcb())
            .configure_window(self.xid.get(), &place)
            .map(VoidCookie::ignore_error);
        self.take_input_on(page);
    }

    /// A press on the shadow is not on the page: what is behind takes it.
    fn take_input_on(&self, page: Bounds<i32>) {
        let xcb = self.connection.xcb();
        if self.colormap.is_none()
            || !matches!(
                xcb.extension_information(shape::X11_EXTENSION_NAME),
                Ok(Some(_))
            )
        {
            return;
        }
        // Both fit: the X window around the page does.
        let at = |value: i32| i16::try_from(value).unwrap_or(i16::MAX);
        let side = |value: i32| u16::try_from(value).unwrap_or(u16::MAX);
        let page = Rectangle {
            x: at(page.origin.x),
            y: at(page.origin.y),
            width: side(page.size.width),
            height: side(page.size.height),
        };
        let _: Result<(), _> = xcb
            .shape_rectangles(
                shape::SO::SET,
                shape::SK::INPUT,
                ClipOrdering::UNSORTED,
                self.xid.get(),
                0,
                0,
                &[page],
            )
            .map(VoidCookie::ignore_error);
    }

    fn unmap(&self) {
        let xcb = self.connection.xcb();
        let _: Result<(), _> = (xcb.unmap_window(self.xid.get()))
            .map(VoidCookie::ignore_error)
            .and_then(|()| xcb.flush());
    }
}

impl Drop for PopupWindow {
    fn drop(&mut self) {
        let xcb = self.connection.xcb();
        // The connection may be gone, and the window with it.
        let _: Result<(), _> = (xcb.destroy_window(self.xid.get())).map(VoidCookie::ignore_error);
        if let Some(colormap) = self.colormap {
            let _: Result<(), _> = xcb.free_colormap(colormap).map(VoidCookie::ignore_error);
        }
        let _: Result<(), _> = xcb.flush();
    }
}

/// What a renderer draws a popup's page through. A popup's frames are paced by its window's.
struct PopupTarget {
    native: Arc<PopupWindow>,
    retirement: Retirement,
}

impl PopupTarget {
    fn is_gone(&self) -> bool {
        self.retirement.is_retired() || self.native.gone.load(Ordering::Acquire)
    }
}

impl HasWindowHandle for PopupTarget {
    #[expect(
        unsafe_code,
        reason = "a raw window handle is borrowed for as long as the target lives"
    )]
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        if self.is_gone() {
            return Err(HandleError::Unavailable);
        }
        let mut handle = XcbWindowHandle::new(self.native.xid);
        handle.visual_id = self.native.visual;
        // SAFETY: the X window is destroyed as the last `Arc<PopupWindow>` drops, and this target,
        // which the borrow and every surface made from the handle keep alive, holds one.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xcb(handle)) })
    }
}

impl HasDisplayHandle for PopupTarget {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        if self.is_gone() {
            return Err(HandleError::Unavailable);
        }
        self.native.driver.display_handle()
    }
}

impl flui_platform::SurfaceTarget for PopupTarget {
    /// The server, so that no present waits for a popup of its own.
    fn frame_pacing(&self) -> flui_platform::FramePacing {
        flui_platform::FramePacing::Compositor
    }

    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    /// The X window goes with its last holder, which a target kept is.
    fn keep_past_close(&self) {}
}
