//! A window's popups on surfaces of their own (ADR-0536 §4, §5, §9): each an `xdg_popup` of the
//! window, which the compositor places from an `xdg_positioner` and may move or take away.
//!
//! A command only says what popups the window is to show. The window brings the compositor there at
//! the owner's turn: once it is mapped itself, since a popup's parent must be, and with one request
//! to move a popup on its way at a time, so a page that changes with every frame asks for its
//! newest place once the compositor answered the one before.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::PopupId;
use flui_foundation::geometry::{Offset, Point, Rect, Size, WindowMetrics};
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::popup::{
    Corner, PopupCommand, PopupDismissal, PopupEvent, PopupShow, PopupSurface, PopupSurfaceChange,
    Positioner, ShownPopups,
};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_region::{self, WlRegion};
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{
    self, Anchor, ConstraintAdjustment, Gravity, XdgPositioner,
};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};

use super::surface::{SurfaceHandle, wayland_display, wayland_window};
use super::{RoleMaker, WaylandWindow, client_frame, scale};
use crate::owner::linux::wayland::{SeatPopup, WaylandState};
use crate::owner::window_delivery::Retirement;

/// The room around a page on its surface for the shadow it casts, in logical pixels: what one at
/// Material's elevation 8 takes. The compositor places the page without it.
const SHADOW: i32 = 32;

/// A rectangle as the protocol counts: from the parent's window geometry, in logical pixels.
type Placed = (i32, i32, i32, i32);

/// What the compositor said of one popup, recorded by the dispatch of its objects until the owner
/// looks. The user data of each of them, so it is `Send + Sync`.
#[derive(Default)]
pub(crate) struct PopupRecord {
    told: CrossThreadMutex<PopupConfigure>,
    /// The surface was taken back: its handles answer no more.
    gone: AtomicBool,
}

#[derive(Default)]
struct PopupConfigure {
    /// The popup's rectangle, waiting for its `xdg_surface.configure`.
    placed: Option<Placed>,
    /// The request the next configure answers.
    repositioned: Option<u32>,
    /// A complete configure, waiting to be acknowledged.
    configure: Option<Configure>,
    /// The compositor took the popup away.
    done: bool,
    /// The compositor showed a frame of it, so it may have popups of its own.
    mapped: bool,
}

#[derive(Clone, Copy)]
struct Configure {
    serial: u32,
    /// `None` where the popup stays where it was.
    placed: Option<Placed>,
    /// The newest request answered since the owner looked last.
    answers: Option<u32>,
}

/// The popups of a window: those it is asked to show, and those the compositor has.
#[derive(Default)]
pub(super) struct Popups {
    asked: RefCell<ShownPopups>,
    /// In the order they opened.
    shown_popups: RefCell<Vec<ShownPopup>>,
}

impl Popups {
    /// The popup the compositor has on popup `id`, the last opened.
    fn last_on(&self, id: PopupId) -> Option<PopupId> {
        let shown_popups = self.shown_popups.borrow();
        let mut on_top = shown_popups.iter().rev();
        on_top
            .find(|shown_popup| shown_popup.show.parent == Some(id))
            .map(ShownPopup::id)
    }
}

/// One popup the compositor has.
struct ShownPopup {
    record: Arc<PopupRecord>,
    surface: Arc<SurfaceHandle>,
    xdg_surface: XdgSurface,
    popup: XdgPopup,
    viewport: Option<WpViewport>,
    /// The request the compositor answered last; the first before it answered any.
    show: PopupShow,
    /// The one it has not answered yet, by its token: `None` for the one that opened the popup.
    awaited: Option<(Option<u32>, PopupShow)>,
    /// The window geometry of its parent as the newest request was made: its places count from
    /// there.
    asked_in: client_frame::Rect,
    /// The token of the next.
    next_token: u32,
    /// Where it is on its parent, once the compositor said.
    placed: Option<Placed>,
    /// Where on the window's content its owner was told it is.
    reported: Option<Rect>,
    /// The size and the scale of the surface the renderer was told of.
    told: Option<WindowMetrics>,
}

impl ShownPopup {
    fn id(&self) -> PopupId {
        self.show.id
    }

    /// The newest request the compositor was sent.
    fn newest(&self) -> &PopupShow {
        self.awaited.as_ref().map_or(&self.show, |(_, show)| show)
    }

    /// Destroy its objects, the role before the surface it is of.
    fn destroy(self) {
        self.record.gone.store(true, Ordering::Release);
        if let Some(viewport) = self.viewport {
            viewport.destroy();
        }
        self.popup.destroy();
        self.xdg_surface.destroy();
    }

    /// Take `configure`: where the popup is, and which request that answers. The surface shows it
    /// with the renderer's next frame, or at once where a viewport sizes the frame it has.
    fn take(&mut self, configure: Configure, queue: &QueueHandle<WaylandState>, maker: &RoleMaker) {
        let answers = match &self.awaited {
            Some((token, _)) => token.is_none() || *token == configure.answers,
            None => false,
        };
        if answers && let Some((_, show)) = self.awaited.take() {
            self.show = show;
        }
        let first = self.placed.is_none();
        let before = self.placed;
        if let Some((x, y, width, height)) = configure.placed {
            self.placed = Some((x, y, width.max(1), height.max(1)));
        }
        if let Some((.., width, height)) = self.placed
            && before.map(|(.., w, h)| (w, h)) != Some((width, height))
        {
            self.xdg_surface
                .set_window_geometry(SHADOW, SHADOW, width, height);
            // A press on the shadow is not on the page.
            let region = maker.compositor.create_region(queue, ());
            region.add(SHADOW, SHADOW, width, height);
            self.surface.0.set_input_region(Some(&region));
            region.destroy();
            if let Some(viewport) = &self.viewport {
                let (width, height) = with_shadow(width, height);
                viewport.set_destination(width, height);
            }
        }
        self.xdg_surface.ack_configure(configure.serial);
        if first {
            // Answered once the renderer's first frame is on the screen.
            self.surface.0.frame(queue, Arc::clone(&self.record));
        }
        let resized = before.map(|(.., w, h)| (w, h)) != self.placed.map(|(.., w, h)| (w, h));
        if !first && (self.viewport.is_some() || !resized) {
            self.surface.0.commit();
        }
    }
}

fn with_shadow(width: i32, height: i32) -> (i32, i32) {
    (
        width.saturating_add(2 * SHADOW),
        height.saturating_add(2 * SHADOW),
    )
}

/// `positioner`'s anchor rectangle, in whole pixels of the window geometry `geometry`: it covers
/// the one asked for as far as that lies on the window, and a pixel at least, as the protocol has
/// it.
fn anchor_on(geometry: client_frame::Rect, anchor: Rect) -> Placed {
    let along = |low: f64, high: f64, start: f64, extent: f64| {
        let extent = client_frame::rounded(extent).max(1);
        let low = client_frame::rounded((low - start).floor()).clamp(0, extent - 1);
        let high = client_frame::rounded((high - start).ceil()).clamp(low + 1, extent);
        (low, high - low)
    };
    let (x, width) = along(anchor.left(), anchor.right(), geometry.x, geometry.width);
    let (y, height) = along(anchor.top(), anchor.bottom(), geometry.y, geometry.height);
    (x, y, width, height)
}

/// Where a popup is on the window's content that is at `placed` of a parent whose geometry starts
/// at `parent`.
fn on_content(parent: Point<f64>, (x, y, width, height): Placed) -> Rect {
    Rect::from_ltwh(
        f64::from(x) + parent.x,
        f64::from(y) + parent.y,
        f64::from(width),
        f64::from(height),
    )
}

fn anchor_of(corner: Corner) -> Anchor {
    match (corner.x, corner.y) {
        (0, -1) => Anchor::Top,
        (0, 1) => Anchor::Bottom,
        (-1, 0) => Anchor::Left,
        (1, 0) => Anchor::Right,
        (-1, -1) => Anchor::TopLeft,
        (-1, 1) => Anchor::BottomLeft,
        (1, -1) => Anchor::TopRight,
        (1, 1) => Anchor::BottomRight,
        _ => Anchor::None,
    }
}

fn gravity_of(corner: Corner) -> Gravity {
    match (corner.x, corner.y) {
        (0, -1) => Gravity::Top,
        (0, 1) => Gravity::Bottom,
        (-1, 0) => Gravity::Left,
        (1, 0) => Gravity::Right,
        (-1, -1) => Gravity::TopLeft,
        (-1, 1) => Gravity::BottomLeft,
        (1, -1) => Gravity::TopRight,
        (1, 1) => Gravity::BottomRight,
        _ => Gravity::None,
    }
}

fn adjustment_of(asked: &Positioner) -> ConstraintAdjustment {
    let [flip_x, flip_y] = asked.flip;
    let [slide_x, slide_y] = asked.slide;
    let [resize_x, resize_y] = asked.resize;
    [
        (flip_x, ConstraintAdjustment::FlipX),
        (flip_y, ConstraintAdjustment::FlipY),
        (slide_x, ConstraintAdjustment::SlideX),
        (slide_y, ConstraintAdjustment::SlideY),
        (resize_x, ConstraintAdjustment::ResizeX),
        (resize_y, ConstraintAdjustment::ResizeY),
    ]
    .into_iter()
    .filter_map(|(may, how)| may.then_some(how))
    .fold(ConstraintAdjustment::empty(), |all, how| all | how)
}

impl WaylandWindow {
    /// Take a command about a popup; the compositor hears of it at the owner's turn, since the
    /// window's handler, which may be what runs this, could not let go of a surface meanwhile.
    pub(super) fn ask_popup(&self, command: PopupCommand) {
        let on_screen = self.visible.get();
        self.popups.asked.borrow_mut().take(command, on_screen);
        if let Some(waker) = self.waker.upgrade() {
            waker.wake();
        }
    }

    /// Bring the popups to what they were last asked to be and what the compositor said of them,
    /// and tell the handler.
    pub(super) fn settle_popups(&self) {
        let mut failure = FirstPanic::new();
        self.take_unasked_popups(&mut failure);
        self.hear_of_popups(&mut failure);
        // Only now is the state published that says why.
        let left = self.popups.asked.borrow_mut().take_left();
        for popup in left {
            let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
            failure.contain(|| self.delivery.dispatch_popup(popup, gone));
        }
        if !self.closed.get() && self.is_mapped() {
            self.ask_for_popups();
        }
        failure.resume();
    }

    /// Carry out what the compositor said of each popup: those it took away, the one on top first,
    /// then the surfaces of the rest, then their places.
    fn hear_of_popups(&self, failure: &mut FirstPanic) {
        let geometry = self.window_geometry();
        let mut done = Vec::new();
        let mut placed = Vec::new();
        let mut corners = Vec::new();
        // Each parent comes before the popups on it, so its place is the newest here.
        let mut pages: Vec<(PopupId, Rect)> = Vec::new();
        for shown_popup in self.popups.shown_popups.borrow_mut().iter_mut() {
            let (gone, configure) = {
                let mut told = shown_popup.record.told.lock();
                (told.done, told.configure.take())
            };
            if gone {
                done.push(shown_popup.id());
                continue;
            }
            let is_told = configure.is_some();
            if let Some(configure) = configure {
                shown_popup.take(configure, &self.queue, &self.maker);
            }
            let Some(at) = shown_popup.placed else {
                continue;
            };
            let parent = match shown_popup.show.parent {
                Some(parent) => pages
                    .iter()
                    .find(|(id, _)| *id == parent)
                    .map(|(_, at)| *at),
                None => Some(Rect::from_ltwh(geometry.x, geometry.y, 0.0, 0.0)),
            };
            let Some(parent) = parent else {
                continue;
            };
            let rect = on_content(parent.origin(), at);
            pages.push((shown_popup.id(), rect));
            // One that moved with its parent is heard of too.
            if !is_told && shown_popup.reported == Some(rect) {
                continue;
            }
            shown_popup.reported = Some(rect);
            let corner = rect.origin() - Offset::new(f64::from(SHADOW), f64::from(SHADOW));
            corners.push((shown_popup.surface.0.clone(), (corner.x, corner.y)));
            let event = PopupEvent::Placed {
                generation: shown_popup.show.generation,
                rect,
                side: shown_popup
                    .show
                    .page
                    .side_at(match shown_popup.show.parent {
                        Some(_) => on_content(Point::ZERO, at),
                        None => rect,
                    }),
            };
            placed.push((shown_popup.id(), event));
        }
        // A field's store, application code, says where the caret is: with no popup borrowed.
        for (surface, corner) in corners {
            failure.contain(|| self.input.popup_placed(&surface, corner));
            failure.contain(|| self.drag.popup_placed(self.id, &surface, corner));
        }
        for popup in done.into_iter().rev() {
            self.dismiss_popup(popup, failure);
        }
        self.tell_popup_surfaces(failure);
        for (popup, event) in placed.into_iter().rev() {
            // One that went since, with no surface or closed by what heard of another, has no place.
            let stands = self.popups.asked.borrow_mut().report(popup, &event);
            if stands {
                failure.contain(|| self.delivery.dispatch_popup(popup, event));
            }
        }
    }

    /// The window system took popup `id` away, and with it those on it, which the compositor has
    /// destroyed first.
    fn dismiss_popup(&self, id: PopupId, failure: &mut FirstPanic) {
        loop {
            let child = self.popups.asked.borrow().last_on(id);
            let Some(child) = child else { break };
            self.dismiss_popup(child, failure);
        }
        self.take_popup(id, failure);
        let event = PopupEvent::Dismissed(PopupDismissal::System);
        if self.popups.asked.borrow_mut().report(id, &event) {
            failure.contain(|| self.delivery.dispatch_popup(id, event));
        }
    }

    /// Tell the renderer of each popup's surface that is new to it, or is of another size or scale.
    fn tell_popup_surfaces(&self, failure: &mut FirstPanic) {
        let window = self.buffer_scale(&self.applied_state.borrow());
        let mut tell = Vec::new();
        let mut undrawable = Vec::new();
        for shown_popup in self.popups.shown_popups.borrow_mut().iter_mut() {
            let Some((.., width, height)) = shown_popup.placed else {
                continue;
            };
            let (width, height) = with_shadow(width, height);
            let size = Size::new(f64::from(width), f64::from(height));
            let metrics = scale::metrics(size, window.fitted(size));
            if metrics.is_none() {
                undrawable.push(shown_popup.id());
            }
            let Some(metrics) = metrics.filter(|metrics| shown_popup.told != Some(*metrics)) else {
                continue;
            };
            shown_popup.told = Some(metrics);
            let target = Arc::new(PopupTarget {
                surface: Arc::clone(&shown_popup.surface),
                connection: self.connection.clone(),
                record: Arc::clone(&shown_popup.record),
                retirement: self.delivery.retirement(),
            });
            let corner = f64::from(SHADOW);
            let surface = PopupSurface::new(target, metrics.physical(), metrics.scale())
                .corner(Point::new(corner, corner));
            tell.push((shown_popup.id(), surface));
        }
        for (popup, surface) in tell {
            let change = PopupSurfaceChange::Shown(surface);
            failure.contain(|| self.delivery.dispatch_popup_surface(popup, change));
        }
        for popup in undrawable.into_iter().rev() {
            self.dismiss_popup(popup, failure);
        }
    }

    /// Take away each popup the window is asked for no more, the one on top first.
    fn take_unasked_popups(&self, failure: &mut FirstPanic) {
        loop {
            let unasked = {
                let asked = self.popups.asked.borrow();
                let shown_popups = self.popups.shown_popups.borrow();
                let wanted = |id| asked.as_slice().iter().any(|show| show.id == id);
                shown_popups
                    .iter()
                    .rev()
                    .map(ShownPopup::id)
                    .find(|id| !wanted(*id))
            };
            let Some(popup) = unasked else {
                return;
            };
            self.take_popup(popup, failure);
        }
    }

    /// The window leaves the screen, or closes: its popups go before it, the one on top first.
    /// Nobody hears of those a closed one had. One asked for again as another lets go of its surface
    /// goes too: the window's role outlives none of them.
    pub(super) fn take_popups(&self, failure: &mut FirstPanic) {
        if self.closed.get() {
            self.popups.asked.borrow_mut().clear();
        } else {
            self.popups.asked.borrow_mut().leave();
        }
        loop {
            let Some(popup) = self.popups.shown_popups.borrow().last().map(ShownPopup::id) else {
                return;
            };
            self.take_popup(popup, failure);
        }
    }

    /// The renderer lets go of the surface of popup `id`, and the compositor of the popup.
    fn take_popup(&self, id: PopupId, failure: &mut FirstPanic) {
        // One still wanted opens again, on the parent that is asked for next.
        loop {
            let child = self.popups.last_on(id);
            let Some(child) = child else { break };
            self.take_popup(child, failure);
        }
        let taken = {
            let mut shown_popups = self.popups.shown_popups.borrow_mut();
            let at = shown_popups
                .iter()
                .position(|shown_popup| shown_popup.id() == id);
            at.map(|at| shown_popups.remove(at))
        };
        let Some(taken) = taken else {
            return;
        };
        if taken.told.is_some() {
            let release = PopupSurfaceChange::Release;
            failure.contain(|| self.delivery.dispatch_popup_surface(id, release));
        }
        self.last_input.surface_gone(&taken.surface.0);
        self.input.detach_popup(&taken.surface.0);
        failure.contain(|| self.drag.popup_gone(&taken.surface.0));
        taken.destroy();
    }

    /// Destroy the popups with no word to the handler, which was let go of.
    pub(super) fn drop_popups(&mut self) {
        while let Some(shown_popup) = self.popups.shown_popups.get_mut().pop() {
            shown_popup.destroy();
        }
    }

    /// Ask the compositor for each popup it does not have, and to move each that is to be
    /// elsewhere, once it answered the last request about that one.
    fn ask_for_popups(&self) {
        let asked = self.popups.asked.borrow();
        for show in asked.as_slice() {
            let mut held = self.popups.shown_popups.borrow_mut();
            // One on a popup that is not on the screen yet, or no more, waits for it.
            let Some(geometry) = self.parent_geometry(show, &held) else {
                continue;
            };
            if let Some(shown_popup) = held
                .iter_mut()
                .find(|shown_popup| shown_popup.id() == show.id)
            {
                // A title bar that came or went moved what the places count from.
                let moved = shown_popup.newest().generation != show.generation
                    || shown_popup.asked_in != geometry;
                if shown_popup.awaited.is_none() && moved {
                    let token = shown_popup.next_token;
                    shown_popup.next_token = token.wrapping_add(1);
                    let positioner = self.positioner(show, geometry);
                    shown_popup.popup.reposition(&positioner, token);
                    positioner.destroy();
                    shown_popup.awaited = Some((Some(token), show.clone()));
                    shown_popup.asked_in = geometry;
                }
            } else if let Some(opened) = self.open_popup(show, geometry, &held) {
                held.push(opened);
            }
        }
    }

    /// The window geometry of what `show` stands on: the window, or a popup of those `held` that
    /// the compositor shows.
    fn parent_geometry(&self, show: &PopupShow, held: &[ShownPopup]) -> Option<client_frame::Rect> {
        let Some(parent) = show.parent else {
            return Some(self.window_geometry());
        };
        let parent = held.iter().find(|shown_popup| shown_popup.id() == parent)?;
        let (.., width, height) = parent.placed?;
        let is_mapped = parent.record.told.lock().mapped;
        is_mapped.then(|| client_frame::Rect {
            x: 0.0,
            y: 0.0,
            width: f64::from(width),
            height: f64::from(height),
        })
    }

    /// Make the popup of `show`. It takes the pointer and the keyboard under the press that opened
    /// it, and the compositor takes it away at a press on another client. One grab serves the
    /// application: a second must be of a popup of the one that has the first, and a popup of a
    /// popup names no press here. A press on any surface of the application reaches it during the
    /// grab, one on a popup of the popup that grabs too. `geometry` is its parent's, one of `held` or the window.
    fn open_popup(
        &self,
        show: &PopupShow,
        geometry: client_frame::Rect,
        held: &[ShownPopup],
    ) -> Option<ShownPopup> {
        let roles = self.roles.borrow();
        let parent = match show.parent {
            Some(parent) => {
                &held
                    .iter()
                    .find(|shown_popup| shown_popup.id() == parent)?
                    .xdg_surface
            }
            None => &roles.as_ref()?.xdg_surface,
        };
        let record = Arc::new(PopupRecord::default());
        let queue = &self.queue;
        let surface = (self.maker.compositor).create_surface(queue, Arc::clone(&record));
        let xdg_surface =
            (self.maker.wm_base).get_xdg_surface(&surface, queue, Arc::clone(&record));
        let positioner = self.positioner(show, geometry);
        let popup = xdg_surface.get_popup(Some(parent), &positioner, queue, Arc::clone(&record));
        positioner.destroy();
        let viewport = (self.maker.viewporter.as_ref())
            .map(|viewporter| viewporter.get_viewport(&surface, queue, ()));
        let press = show.opened_by.filter(|_| !self.input.popup_grabs());
        let named = press.and_then(|press| self.input.serial_of(press));
        // Before the first commit, which maps the popup with its grab.
        if let Some((seat, serial)) = &named {
            popup.grab(seat, *serial);
        }
        // With no buffer: the compositor answers with the first configure.
        surface.commit();
        self.input.attach_popup(SeatPopup {
            window: self.id,
            id: show.id,
            surface: surface.clone(),
            corner: (f64::from(SHADOW), f64::from(SHADOW)),
            grabs: named.is_some(),
        });
        Some(ShownPopup {
            record,
            surface: Arc::new(SurfaceHandle(surface)),
            xdg_surface,
            popup,
            viewport,
            show: show.clone(),
            awaited: Some((None, show.clone())),
            asked_in: geometry,
            next_token: 1,
            placed: None,
            reported: None,
            told: None,
        })
    }

    /// What the compositor is asked to place `show` by, on a parent of `geometry`.
    fn positioner(&self, show: &PopupShow, geometry: client_frame::Rect) -> XdgPositioner {
        let asked = show.page.positioner();
        let positioner = self.maker.wm_base.create_positioner(&self.queue, ());
        let whole = |side: f64| client_frame::rounded(side.ceil()).max(1);
        positioner.set_size(whole(asked.size.width), whole(asked.size.height));
        let bounds = Rect::from_ltwh(geometry.x, geometry.y, geometry.width, geometry.height);
        let (anchor, offset) = asked.anchor_within(bounds);
        let (x, y, width, height) = anchor_on(geometry, anchor);
        positioner.set_anchor_rect(x, y, width, height);
        positioner.set_anchor(anchor_of(asked.anchor));
        positioner.set_gravity(gravity_of(asked.gravity));
        positioner.set_offset(
            client_frame::rounded(offset.dx),
            client_frame::rounded(offset.dy),
        );
        positioner.set_constraint_adjustment(adjustment_of(&asked));
        // Placed again as what it stands by changes.
        positioner.set_reactive();
        positioner
    }

    /// Draw a blank frame on the surface of popup `id`, as a renderer told of it would; `false`
    /// before it is told of one.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn present_blank_popup(&self, id: PopupId) -> bool {
        let shown_popups = self.popups.shown_popups.borrow();
        let told = (shown_popups
            .iter()
            .find(|shown_popup| shown_popup.id() == id))
        .and_then(|shown_popup| Some((shown_popup, shown_popup.told?)));
        told.is_some_and(|(shown_popup, told)| {
            self.attach_blank(&shown_popup.surface.0, told.physical())
        })
    }

    /// What the compositor takes for the window, from the corner of its content: a title bar the
    /// window draws itself is above that.
    fn window_geometry(&self) -> client_frame::Rect {
        let applied = self.applied_state.borrow();
        applied.geometry.unwrap_or_else(|| {
            let content = applied.sizing.content();
            client_frame::Rect {
                x: 0.0,
                y: 0.0,
                width: content.width,
                height: content.height,
            }
        })
    }
}

/// What a renderer draws a popup's page through. It keeps the surface and the connection as a
/// window's target does; a popup's frames are paced by its window's.
struct PopupTarget {
    surface: Arc<SurfaceHandle>,
    connection: Connection,
    record: Arc<PopupRecord>,
    retirement: Retirement,
}

impl PopupTarget {
    fn is_gone(&self) -> bool {
        self.retirement.is_retired() || self.record.gone.load(Ordering::Acquire)
    }
}

impl HasWindowHandle for PopupTarget {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        if self.is_gone() {
            return Err(HandleError::Unavailable);
        }
        wayland_window(&self.surface)
    }
}

impl HasDisplayHandle for PopupTarget {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        if self.is_gone() {
            return Err(HandleError::Unavailable);
        }
        wayland_display(&self.connection)
    }
}

impl flui_platform::SurfaceTarget for PopupTarget {
    /// The compositor, so that no present waits for a popup it does not draw.
    fn frame_pacing(&self) -> flui_platform::FramePacing {
        flui_platform::FramePacing::Compositor
    }

    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    /// The surface goes with its last holder, which a target kept is.
    fn keep_past_close(&self) {}
}

impl Dispatch<XdgPopup, Arc<PopupRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        _: &XdgPopup,
        event: xdg_popup::Event,
        record: &Arc<PopupRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut told = record.told.lock();
        match event {
            xdg_popup::Event::Configure {
                x,
                y,
                width,
                height,
            } => told.placed = Some((x, y, width, height)),
            xdg_popup::Event::Repositioned { token } => told.repositioned = Some(token),
            xdg_popup::Event::PopupDone => told.done = true,
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, Arc<PopupRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        _: &XdgSurface,
        event: xdg_surface::Event,
        record: &Arc<PopupRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            let mut told = record.told.lock();
            // One the owner did not look at yet is acknowledged with this one.
            let last = told.configure.take();
            let placed = told.placed.take();
            let answers = told.repositioned.take();
            told.configure = Some(Configure {
                serial,
                placed: placed.or(last.and_then(|last| last.placed)),
                answers: answers.or(last.and_then(|last| last.answers)),
            });
        }
    }
}

impl Dispatch<WlCallback, Arc<PopupRecord>> for WaylandState {
    /// The frame a popup was drawn with first is on the screen.
    fn event(
        _: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        record: &Arc<PopupRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            record.told.lock().mapped = true;
        }
    }
}

impl Dispatch<WlSurface, Arc<PopupRecord>> for WaylandState {
    /// A popup is drawn at its window's scale, wherever it is.
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: wl_surface::Event,
        _: &Arc<PopupRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgPositioner, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &XdgPositioner,
        _: xdg_positioner::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A positioner has no events.
    }
}

impl Dispatch<WlRegion, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WlRegion,
        _: wl_region::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A region has no events.
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A title bar of the window's own starts its geometry above its content: an anchor is told
    /// from there and a place read back from there. What lies past the geometry is left out of the
    /// anchor, which keeps a pixel.
    ///
    /// Red-check: leave the geometry's origin out of either.
    /// ```diff linux
    /// src/window/linux/wayland/toplevel/popups.rs
    /// -    let (y, height) = along(anchor.top(), anchor.bottom(), geometry.y, geometry.height);
    /// +    let (y, height) = along(anchor.top(), anchor.bottom(), 0.0, geometry.height);
    /// ```
    /// ```diff linux
    /// src/window/linux/wayland/toplevel/popups.rs
    /// -        f64::from(y) + parent.y,
    /// +        f64::from(y),
    /// ```
    #[test]
    fn places_count_from_the_window_geometry() {
        let geometry = client_frame::Rect {
            x: 0.0,
            y: -32.0,
            width: 300.0,
            height: 232.0,
        };
        let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
        assert_eq!(anchor_on(geometry, anchor), (20, 62, 100, 24));
        assert_eq!(
            on_content(Point::new(geometry.x, geometry.y), (20, 90, 180, 90)),
            Rect::from_ltwh(20.0, 58.0, 180.0, 90.0)
        );
        let wide = Rect::from_ltrb(-10.0, 190.5, 400.0, 260.0);
        assert_eq!(anchor_on(geometry, wide), (0, 222, 300, 10));
        let outside = Rect::from_ltrb(400.0, 300.0, 420.0, 320.0);
        assert_eq!(anchor_on(geometry, outside), (299, 231, 1, 1));
    }
}
