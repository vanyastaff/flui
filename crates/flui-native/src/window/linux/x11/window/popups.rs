//! A window's popups on surfaces of their own (ADR-0536 §3, §5, §8, §9): each an override-redirect
//! window at the place the frame gave its page, which no window manager moves or frames.
//!
//! A command only says what popups the window is to show. The window brings the server there at the
//! owner's turn, once it is on the screen itself, and moves a popup with its own content. A menu a
//! press opened holds the pointer and the keyboard (`LoopInput::popup_opened`).

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::PopupId;
use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size, snap};
use flui_foundation::panic::FirstPanic;
use flui_platform::popup::{
    PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupPage, PopupShow, PopupSurface,
    PopupSurfaceChange, ShownPopups,
};
use flui_platform::{CursorGrab, DisplaySnapshot, MAX_SURFACE_EXTENT, WindowMode};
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
use crate::owner::window_delivery::Retirement;
use crate::window::linux::x11::placement::device_extent;
use crate::window::work_areas::work_areas;

/// The room around a page on its surface for the shadow it casts, in logical pixels: what one at
/// Material's elevation 8 takes.
const SHADOW: f64 = 32.0;

/// The popups of a window: those it is asked to show, and those the server has.
#[derive(Default)]
pub(super) struct Popups {
    asked: RefCell<ShownPopups>,
    /// In the order they opened.
    shown: RefCell<Vec<Shown>>,
}

/// One popup the server has.
struct Shown {
    id: PopupId,
    native: Arc<PopupWindow>,
    /// The room around the page, in device pixels: none where nothing blends it with what is
    /// behind.
    shadow: i32,
    placed: Placed,
    /// The scale the renderer was told of with the size of `placed`.
    told: Option<(Size<i32>, DevicePixelRatio)>,
    taken_away: Rc<Cell<Option<PopupDismissal>>>,
}

/// Where a popup is, in device pixels: its X window on the root window, the shadow counted in.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    at: (i16, i16),
    size: (u16, u16),
    /// The page on that X window.
    page: Bounds<i32>,
}

impl Placed {
    /// `page` of a window at `scale` whose content starts at the root window's `content`, with
    /// `shadow` around it. `None` for one with no place, or one X11's numbers do not hold.
    fn of(
        page: &PopupPage,
        content: Point<i32>,
        scale: DevicePixelRatio,
        shadow: i32,
    ) -> Option<Self> {
        let at = page.at?;
        let along = |origin: i32, at: f64| {
            let corner = f64::from(origin) + snap(scale.to_device(at)) - f64::from(shadow);
            let range = f64::from(i16::MIN)..=f64::from(i16::MAX);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a whole number checked inside the i16 range"
            )]
            range.contains(&corner).then_some(corner as i16)
        };
        let extent = page.size.get();
        let across = |side: f64| {
            let page = i32::from(device_extent(side, scale)?);
            let surface = u16::try_from(page + 2 * shadow).ok()?;
            (u32::from(surface) <= MAX_SURFACE_EXTENT).then_some((page, surface))
        };
        let (width, height) = (across(extent.width)?, across(extent.height)?);
        Some(Self {
            at: (along(content.x, at.x)?, along(content.y, at.y)?),
            size: (width.1, height.1),
            page: Bounds::new(Point::new(shadow, shadow), Size::new(width.0, height.0)),
        })
    }

    fn surface_size(self) -> Size<i32> {
        Size::new(i32::from(self.size.0), i32::from(self.size.1))
    }
}

impl X11Window {
    /// Take a command about a popup; the server hears of it at the owner's turn, since the
    /// window's handler, which may be what runs this, could not let go of a surface meanwhile.
    pub(super) fn ask_popup(&self, command: PopupCommand) {
        let on_screen = self.viewable();
        self.popups.asked.borrow_mut().take(command, on_screen);
        self.owe_popups();
        if let Err(error) = self.doorbell.ring() {
            tracing::error!(%error, "a popup could not wake the X11 loop");
        }
    }

    /// The loop brings the popups up to date at the turn's read.
    fn owe_popups(&self) {
        if let Some(windows) = self.windows.upgrade() {
            windows.popups_owed.set(true);
        }
    }

    /// Whether the window is on the screen, where its popups may be.
    fn viewable(&self) -> bool {
        let record = self.record.borrow();
        // A window manager may keep a minimized window mapped.
        let minimized = record.mode == WindowMode::Minimized;
        !self.closed.get() && self.mapped.get() && record.viewable && !minimized
    }

    /// Where a popup of the window may go, its content starting at `content` of the root window.
    pub(super) fn popup_area(
        displays: Option<&DisplaySnapshot>,
        content: Point<i32>,
        scale: DevicePixelRatio,
    ) -> PopupArea {
        let content = Point::new(f64::from(content.x), f64::from(content.y));
        displays
            .and_then(|displays| work_areas(displays, content, scale))
            .map_or(PopupArea::Inside, PopupArea::Screen)
    }

    /// Bring the popups to what they were last asked to be, where the window is now, and tell the
    /// handler of those that went.
    pub(super) fn settle_popups(&self) {
        let mut failure = FirstPanic::new();
        if self.viewable() {
            self.take_unasked_popups(&mut failure);
        } else {
            self.take_popups(&mut failure);
        }
        self.dismiss_taken_away(&mut failure);
        // Only now is the state published that says why.
        let left = self.popups.asked.borrow_mut().take_left();
        for popup in left {
            let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
            failure.contain(|| self.delivery.dispatch_popup(popup, gone));
        }
        // What was told above may have hidden the window.
        if self.viewable() {
            self.show_popups(&mut failure);
        }
        if !self.popups.shown.borrow().is_empty() {
            self.owe_popups();
        }
        if let Err(error) = self.xcb().flush() {
            failure.contain(|| tracing::debug!(%error, "cannot show an X11 window's popups"));
        }
        failure.resume();
    }

    /// A popup the input took away goes, as one past every window's press does, and one whose
    /// room for a shadow is no longer what a popup has: the compositing manager came or went, or
    /// the scale changed, and an X window keeps the visual it was made with.
    fn dismiss_taken_away(&self, failure: &mut FirstPanic) {
        let shadow = self.shadow().map(|(_, room)| room);
        let away: Vec<(PopupId, PopupDismissal)> = (self.popups.shown.borrow().iter().rev())
            .filter_map(|shown| {
                let outdated = shadow != Some(shown.shadow);
                let why = shown.taken_away.get();
                Some((
                    shown.id,
                    why.or(outdated.then_some(PopupDismissal::System))?,
                ))
            })
            .collect();
        for (popup, why) in away {
            self.dismiss_popup(popup, why, failure);
        }
    }

    /// The visual a popup of the window is made with, and the room around its page in device
    /// pixels: the shadow is seen through only where a compositing manager blends the popup.
    fn shadow(&self) -> Option<(Option<xproto::Visualid>, i32)> {
        let visual = (self.support().composited)
            .then(|| argb_visual(&self.connection))
            .flatten();
        let scale = self.record.borrow().scale;
        let room = match visual {
            Some(_) => i32::from(device_extent(SHADOW, scale)?),
            None => 0,
        };
        Some((visual, room))
    }

    /// Popup `id` goes for `why`, which its owner hears.
    fn dismiss_popup(&self, id: PopupId, why: PopupDismissal, failure: &mut FirstPanic) {
        self.take_popup(id, failure);
        let event = PopupEvent::Dismissed(why);
        if self.popups.asked.borrow_mut().report(id, &event) {
            failure.contain(|| self.delivery.dispatch_popup(id, event));
        }
    }

    /// Show each popup asked for where the window's content is now, and tell the renderer of each
    /// surface that is new to it, or is of another size or scale.
    fn show_popups(&self, failure: &mut FirstPanic) {
        let (content, scale) = {
            let record = self.record.borrow();
            (record.bounds.map(|on| on.content().origin), record.scale)
        };
        let Some(content) = content else {
            return;
        };
        let mut refused = Vec::new();
        let mut opening = Vec::new();
        for show in self.popups.asked.borrow().as_slice() {
            let mut held = self.popups.shown.borrow_mut();
            let Some(shown) = held.iter_mut().find(|shown| shown.id == show.id) else {
                opening.push(show.clone());
                continue;
            };
            match Placed::of(&show.page, content, scale, shown.shadow) {
                Some(placed) if placed == shown.placed => {}
                Some(placed) => {
                    shown.placed = placed;
                    shown.native.place(placed);
                    self.input.popup_placed(shown.native.xid.get(), placed.page);
                }
                None => refused.push(show.id),
            }
        }
        // Nothing is borrowed: what fails is told to the `tracing` subscriber.
        for show in &opening {
            let opened = self.open_popup(show, content, scale);
            if !opened.as_ref().is_some_and(|(_, stays)| *stays) {
                refused.push(show.id);
            }
            let opened = opened.map(|(opened, _)| opened);
            self.popups.shown.borrow_mut().extend(opened);
        }
        for popup in refused.into_iter().rev() {
            self.dismiss_popup(popup, PopupDismissal::System, failure);
        }
        self.tell_popup_surfaces(scale, failure);
    }

    fn tell_popup_surfaces(&self, scale: DevicePixelRatio, failure: &mut FirstPanic) {
        loop {
            // One at a time: what hears of one may close the window, and the rest with it.
            let news = {
                let mut shown = self.popups.shown.borrow_mut();
                let mut shown = shown.iter_mut();
                let fresh = |shown: &Shown| Some((shown.placed.surface_size(), scale));
                (shown.find(|shown| shown.told != fresh(shown))).map(|shown| {
                    shown.told = fresh(shown);
                    let target = Arc::new(PopupTarget {
                        native: Arc::clone(&shown.native),
                        retirement: self.delivery.retirement(),
                    });
                    let corner = scale.to_logical(f64::from(shown.shadow));
                    let surface = PopupSurface::new(target, shown.placed.surface_size(), scale)
                        .corner(Point::new(corner, corner));
                    (shown.id, surface)
                })
            };
            let Some((popup, surface)) = news else {
                return;
            };
            let change = PopupSurfaceChange::Shown(surface);
            failure.contain(|| self.delivery.dispatch_popup_surface(popup, change));
        }
    }

    /// The popup of `show`, on the screen and heard by the input, and whether it stays: one whose
    /// press may not grab goes again, as a compositor takes it away on Wayland. `None` for one
    /// with no place, or that the server does not make.
    fn open_popup(
        &self,
        show: &PopupShow,
        content: Point<i32>,
        scale: DevicePixelRatio,
    ) -> Option<(Shown, bool)> {
        let (visual, shadow) = self.shadow()?;
        let placed = Placed::of(&show.page, content, scale, shadow)?;
        let native = PopupWindow::open(self, visual, placed).ok()?;
        let taken_away = Rc::new(Cell::new(None));
        let heard = LoopPopup {
            window: self.window_ref(),
            id: show.id,
            xid: native.xid.get(),
            page: placed.page,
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
        let shown = Shown {
            id: show.id,
            native: Arc::new(native),
            shadow,
            placed,
            told: None,
            taken_away,
        };
        Some((shown, stays))
    }

    /// Take away each popup the window is asked for no more, the one on top first.
    fn take_unasked_popups(&self, failure: &mut FirstPanic) {
        loop {
            let unasked = {
                let asked = self.popups.asked.borrow();
                let shown = self.popups.shown.borrow();
                let wanted = |id| asked.as_slice().iter().any(|show| show.id == id);
                let mut on_top = shown.iter().rev().map(|shown| shown.id);
                on_top.find(|id| !wanted(*id))
            };
            let Some(popup) = unasked else {
                return;
            };
            self.take_popup(popup, failure);
        }
    }

    /// The window leaves the screen, or closes: its popups go before it, the one on top first.
    /// Nobody hears of those a closed one had.
    pub(super) fn take_popups(&self, failure: &mut FirstPanic) {
        if self.closed.get() {
            self.popups.asked.borrow_mut().clear();
        } else {
            self.popups.asked.borrow_mut().leave();
            // Its owner hears at the turn's read, after the state that says why.
            self.owe_popups();
        }
        loop {
            let Some(popup) = self.popups.shown.borrow().last().map(|shown| shown.id) else {
                return;
            };
            self.take_popup(popup, failure);
        }
    }

    /// Popup `id` leaves the screen and lets go of what it held, and the renderer of its surface.
    fn take_popup(&self, id: PopupId, failure: &mut FirstPanic) {
        let taken = {
            let mut shown = self.popups.shown.borrow_mut();
            let at = shown.iter().position(|shown| shown.id == id);
            at.map(|at| shown.remove(at))
        };
        let Some(taken) = taken else {
            return;
        };
        failure.contain(|| self.input.popup_closed(taken.native.xid.get()));
        taken.native.unmap();
        if taken.told.is_some() {
            let release = PopupSurfaceChange::Release;
            failure.contain(|| self.delivery.dispatch_popup_surface(id, release));
        }
        taken.native.gone.store(true, Ordering::Release);
    }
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
    /// The popup of `window` at `placed`, mapped: the server gives a grab only to a window on the
    /// screen. Until the first frame it shows what is behind it.
    fn open(
        window: &X11Window,
        visual: Option<xproto::Visualid>,
        placed: Placed,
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
        let (x, y) = placed.at;
        let (width, height) = placed.size;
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
        native.take_input_on(placed.page);
        xcb.map_window(xid)?.ignore_error();
        Ok(native)
    }

    fn place(&self, placed: Placed) {
        let place = ConfigureWindowAux::new()
            .x(i32::from(placed.at.0))
            .y(i32::from(placed.at.1))
            .width(u32::from(placed.size.0))
            .height(u32::from(placed.size.1));
        // What a request fails for, the flush of the turn says.
        let _: Result<(), _> = (self.connection.xcb())
            .configure_window(self.xid.get(), &place)
            .map(VoidCookie::ignore_error);
        self.take_input_on(placed.page);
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
