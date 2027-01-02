//! A window's popups on a host that places them itself (ADR-0536 §3, §5, §8, §9): what it does
//! with them on every window system.
//!
//! A command only says what popups the window is to show. The window brings the window system there
//! at the owner's turn ([`settle`]), once it is on the screen itself, and moves a popup with its
//! own content. What a popup is natively is the host's ([`PopupHost`]).

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::sync::Arc;

use flui_foundation::PopupId;
use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size, device_extent, snap};
use flui_foundation::panic::FirstPanic;
use flui_platform::popup::{
    PopupCommand, PopupDismissal, PopupEvent, PopupPage, PopupShow, PopupSurface,
    PopupSurfaceChange, ShownPopups,
};
use flui_platform::{MAX_SURFACE_EXTENT, SurfaceTarget};

use crate::owner::window_delivery::WindowDelivery;

/// The room around a page on its surface for the shadow it casts, in logical pixels: what one at
/// Material's elevation 8 takes.
const SHADOW: f64 = 32.0;

/// The popups of a window: those it is asked to show, and those the window system has, each as the
/// host holds it natively.
pub(crate) struct Popups<N> {
    asked: RefCell<ShownPopups>,
    /// Those the user pressed outside of, which go at the owner's turn: a popup asked for and not
    /// on the screen yet is one of them.
    #[cfg(any(windows, target_os = "macos"))]
    pressed_outside: RefCell<Vec<PopupId>>,
    /// In the order they opened.
    shown_popups: RefCell<Vec<ShownPopup<N>>>,
}

impl<N> Default for Popups<N> {
    fn default() -> Self {
        Self {
            asked: RefCell::default(),
            #[cfg(any(windows, target_os = "macos"))]
            pressed_outside: RefCell::default(),
            shown_popups: RefCell::default(),
        }
    }
}

/// One popup the window system has.
struct ShownPopup<N> {
    id: PopupId,
    native: N,
    /// The room around the page, in device pixels.
    shadow: i32,
    position: PopupPosition,
    /// The size of `position` and the scale, as the renderer was told of them.
    told: Option<(Size<i32>, DevicePixelRatio)>,
}

impl<N: Clone> Popups<N> {
    /// Whether the window system has any.
    pub(crate) fn is_shown(&self) -> bool {
        !self.shown_popups.borrow().is_empty()
    }

    /// The popup whose native one `is` says it is, copied out of the borrow.
    #[cfg(windows)]
    pub(crate) fn find(&self, is: impl Fn(&N) -> bool) -> Option<(PopupId, N)> {
        let shown = self.shown_popups.borrow();
        let found = shown.iter().find(|shown| is(&shown.native))?;
        Some((found.id, found.native.clone()))
    }

    /// The user pressed outside every popup asked for. `false` where none is.
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn press_outside(&self) -> bool {
        let asked = self.asked.borrow();
        let mut pressed_outside = self.pressed_outside.borrow_mut();
        pressed_outside.clear();
        pressed_outside.extend(asked.as_slice().iter().map(|show| show.id));
        !pressed_outside.is_empty()
    }

    /// What the window system has.
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn natives(&self) -> Vec<N> {
        let shown = self.shown_popups.borrow();
        shown.iter().map(|shown| shown.native.clone()).collect()
    }
}

/// Where a popup is on the desktop, in device pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PopupPosition {
    /// Its surface, the room for the shadow counted in.
    pub(crate) surface: Bounds<i32>,
    /// The page on that surface.
    pub(crate) page: Bounds<i32>,
}

impl PopupPosition {
    /// `page` of a window at `scale` whose content starts at the desktop's `content`, with
    /// `shadow` around it. `None` for one with no place, or past the numbers of a window system.
    fn of(
        page: &PopupPage,
        content: Point<i32>,
        scale: DevicePixelRatio,
        shadow: i32,
    ) -> Option<Self> {
        let at = page.at?;
        let along = |origin: i32, at: f64| {
            let corner = f64::from(origin) + snap(scale.to_device(at)) - f64::from(shadow);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a whole number checked inside the i32 range"
            )]
            let whole = corner as i32;
            (f64::from(whole) == corner).then_some(whole)
        };
        let extent = page.size.get();
        let across = |side: f64| {
            let page = i32::try_from(device_extent(side, scale)?).ok()?;
            let surface = shadow.checked_mul(2)?.checked_add(page)?;
            let fits = u32::try_from(surface).is_ok_and(|side| side <= MAX_SURFACE_EXTENT);
            fits.then_some((page, surface))
        };
        let (width, height) = (across(extent.width)?, across(extent.height)?);
        Some(Self {
            surface: Bounds::new(
                Point::new(along(content.x, at.x)?, along(content.y, at.y)?),
                Size::new(width.1, height.1),
            ),
            page: Bounds::new(Point::new(shadow, shadow), Size::new(width.0, height.0)),
        })
    }
}

/// A window whose host puts popups on the screen where the frame placed them.
///
/// No method is called with a borrow of the window's popups held, so what one does may run the
/// window's own code again.
pub(crate) trait PopupHost {
    /// What the host holds of a popup.
    type Native: Clone;

    fn popups(&self) -> &Popups<Self::Native>;
    fn delivery(&self) -> &WindowDelivery;

    /// Whether the window is on the screen, where its popups may be.
    fn is_on_screen(&self) -> bool;
    fn is_closed(&self) -> bool;

    /// The popups are to be settled at the owner's turn, or again at the next one.
    fn owe_popups(&self);

    /// Where the window's content starts on the desktop, and the scale it is drawn at.
    fn content(&self) -> Option<(Point<i32>, DevicePixelRatio)>;

    /// Whether what a popup of the window shows is blended with what is behind it, so there may be
    /// room for a shadow around its page.
    fn blends_popups(&self) -> bool;

    /// The popup of `show`, on the screen at `position` and heard by the input, and whether it
    /// stays: one that may not take the input goes again. `None` for one the window system does
    /// not make.
    fn open_popup(&self, show: &PopupShow, position: PopupPosition)
    -> Option<(Self::Native, bool)>;

    /// Bring `popup` to `position`; `false` for a place the window system has none of.
    fn move_popup(&self, popup: &Self::Native, position: PopupPosition) -> bool;

    /// Why the window system or the user took `popup` away since the last turn.
    fn taken_away(&self, popup: &Self::Native) -> Option<PopupDismissal>;

    fn popup_target(&self, popup: &Self::Native) -> Arc<dyn SurfaceTarget>;

    /// `popup` leaves the screen and lets go of what it held of the input. Its surface is still
    /// there.
    fn hide_popup(&self, popup: &Self::Native, failure: &mut FirstPanic);

    /// The renderer let go of the surface of `popup`: what is native of it goes.
    fn release_popup(&self, popup: Self::Native);
}

/// Take a command about a popup of `host`. The window system hears of it at the owner's turn: the
/// window's handler, which may be what runs this, could not let go of a surface meanwhile.
pub(crate) fn ask(host: &impl PopupHost, command: PopupCommand) {
    // One closed and asked for again is another, which no press was outside of.
    #[cfg(any(windows, target_os = "macos"))]
    if let PopupCommand::Close(id) = &command {
        let mut pressed_outside = host.popups().pressed_outside.borrow_mut();
        pressed_outside.retain(|pressed| pressed != id);
    }
    let on_screen = host.is_on_screen();
    host.popups().asked.borrow_mut().take(command, on_screen);
    host.owe_popups();
}

/// Bring the popups of `host` to what they were last asked to be, where the window is now, and
/// tell the handler of those that went.
pub(crate) fn settle(host: &impl PopupHost, failure: &mut FirstPanic) {
    if host.is_on_screen() {
        take_unasked(host, failure);
    } else {
        leave(host, failure);
    }
    #[cfg(any(windows, target_os = "macos"))]
    dismiss_pressed_outside(host, failure);
    dismiss_taken_away(host, failure);
    // Only now is the state published that says why.
    let left = host.popups().asked.borrow_mut().take_left();
    for popup in left {
        let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
        failure.contain(|| host.delivery().dispatch_popup(popup, gone));
    }
    // What was told above may have hidden the window.
    if host.is_on_screen() {
        show(host, failure);
    }
    // What the window system ran meanwhile may have closed it, with the last popup not kept yet.
    if host.is_closed() {
        leave(host, failure);
    }
}

/// The window leaves the screen, or closes: its popups go before it, the one on top first. Nobody
/// hears of those a closed one had.
pub(crate) fn take_all(host: &impl PopupHost, failure: &mut FirstPanic) {
    leave(host, failure);
    if !host.is_closed() {
        // Its owner hears at the owner's turn, after the state that says why.
        host.owe_popups();
    }
}

/// Take every popup away, the one on top first; what their owners are to hear is kept.
fn leave(host: &impl PopupHost, failure: &mut FirstPanic) {
    if host.is_closed() {
        host.popups().asked.borrow_mut().clear();
    } else {
        host.popups().asked.borrow_mut().leave();
    }
    loop {
        let on_top = (host.popups().shown_popups.borrow().last()).map(|shown_popup| shown_popup.id);
        let Some(popup) = on_top else {
            return;
        };
        take(host, popup, failure);
    }
}

/// Popup `id` goes for `why`, which its owner hears, after those that belong to it.
pub(crate) fn dismiss(
    host: &impl PopupHost,
    id: PopupId,
    why: PopupDismissal,
    failure: &mut FirstPanic,
) {
    loop {
        let child = host.popups().asked.borrow().last_on(id);
        let Some(child) = child else { break };
        dismiss(host, child, why, failure);
    }
    take(host, id, failure);
    let event = PopupEvent::Dismissed(why);
    let told = host.popups().asked.borrow_mut().report(id, &event);
    if told {
        failure.contain(|| host.delivery().dispatch_popup(id, event));
    }
}

/// The room around the page of a popup, in device pixels at `scale`.
fn shadow(host: &impl PopupHost, scale: DevicePixelRatio) -> Option<i32> {
    if !host.blends_popups() {
        return Some(0);
    }
    i32::try_from(device_extent(SHADOW, scale)?).ok()
}

/// Each popup the user pressed outside of goes, on the screen or not yet, the one on top first.
#[cfg(any(windows, target_os = "macos"))]
fn dismiss_pressed_outside(host: &impl PopupHost, failure: &mut FirstPanic) {
    let pressed_outside = std::mem::take(&mut *host.popups().pressed_outside.borrow_mut());
    for popup in pressed_outside.into_iter().rev() {
        dismiss(host, popup, PopupDismissal::PressOutside, failure);
    }
}

/// A popup taken away by another than its owner goes, and one whose room for a shadow is no longer
/// what a popup has: a native popup keeps what it was made with, and what blends it came or went,
/// or the scale changed.
fn dismiss_taken_away<H: PopupHost>(host: &H, failure: &mut FirstPanic) {
    let room = (host.content()).and_then(|(_, scale)| shadow(host, scale));
    let shown: Vec<(PopupId, H::Native, bool)> = (host.popups().shown_popups.borrow().iter().rev())
        .map(|shown_popup| {
            (
                shown_popup.id,
                shown_popup.native.clone(),
                room != Some(shown_popup.shadow),
            )
        })
        .collect();
    for (popup, native, outdated) in shown {
        let why = (host.taken_away(&native)).or(outdated.then_some(PopupDismissal::System));
        if let Some(why) = why {
            dismiss(host, popup, why, failure);
        }
    }
}

/// Show each popup asked for where the window's content is now, and tell the renderer of each
/// surface that is new to it, or is of another size or scale.
fn show<H: PopupHost>(host: &H, failure: &mut FirstPanic) {
    let Some((content, scale)) = host.content() else {
        return;
    };
    let asked = host.popups().asked.borrow().as_slice().to_vec();
    let mut refused = Vec::new();
    for asked in &asked {
        let held = (host.popups().shown_popups.borrow().iter())
            .find(|shown_popup| shown_popup.id == asked.id)
            .map(|shown_popup| {
                (
                    shown_popup.native.clone(),
                    shown_popup.shadow,
                    shown_popup.position,
                )
            });
        let stays = match held {
            Some((native, shadow, before)) => {
                match PopupPosition::of(&asked.page, content, scale, shadow) {
                    Some(position) if position == before => true,
                    Some(position) => {
                        let moved = host.move_popup(&native, position);
                        let mut shown_popups = host.popups().shown_popups.borrow_mut();
                        if let Some(shown_popup) = shown_popups
                            .iter_mut()
                            .find(|shown_popup| shown_popup.id == asked.id)
                        {
                            shown_popup.position = position;
                        }
                        moved
                    }
                    None => false,
                }
            }
            None => open(host, asked, content, scale, failure),
        };
        if !stays {
            refused.push(asked.id);
        }
    }
    for popup in refused.into_iter().rev() {
        dismiss(host, popup, PopupDismissal::System, failure);
    }
    tell_surfaces(host, scale, failure);
}

/// Whether the popup of `show` opened and stays.
fn open<H: PopupHost>(
    host: &H,
    show: &PopupShow,
    content: Point<i32>,
    scale: DevicePixelRatio,
    failure: &mut FirstPanic,
) -> bool {
    let position = shadow(host, scale).and_then(|shadow| {
        Some((
            shadow,
            PopupPosition::of(&show.page, content, scale, shadow)?,
        ))
    });
    let Some((shadow, position)) = position else {
        return false;
    };
    // What hears of it on the way, of another window too, may panic.
    let mut opened = None;
    failure.contain(|| opened = host.open_popup(show, position));
    let Some((native, stays)) = opened else {
        return false;
    };
    host.popups().shown_popups.borrow_mut().push(ShownPopup {
        id: show.id,
        native,
        shadow,
        position,
        told: None,
    });
    stays
}

fn tell_surfaces<H: PopupHost>(host: &H, scale: DevicePixelRatio, failure: &mut FirstPanic) {
    loop {
        // One at a time: what hears of one may close the window, and the rest with it.
        let news = {
            let mut shown_popups = host.popups().shown_popups.borrow_mut();
            let fresh = |shown_popup: &ShownPopup<H::Native>| {
                Some((shown_popup.position.surface.size, scale))
            };
            let news = (shown_popups.iter_mut())
                .find(|shown_popup| shown_popup.told != fresh(shown_popup));
            news.map(|shown_popup| {
                shown_popup.told = fresh(shown_popup);
                (
                    shown_popup.id,
                    shown_popup.native.clone(),
                    shown_popup.shadow,
                    shown_popup.position,
                )
            })
        };
        let Some((popup, native, shadow, position)) = news else {
            return;
        };
        let corner = scale.to_logical(f64::from(shadow));
        let surface = PopupSurface::new(host.popup_target(&native), position.surface.size, scale)
            .corner(Point::new(corner, corner));
        let change = PopupSurfaceChange::Shown(surface);
        failure.contain(|| host.delivery().dispatch_popup_surface(popup, change));
    }
}

/// Take away each popup the window is asked for no more, the one on top first.
fn take_unasked(host: &impl PopupHost, failure: &mut FirstPanic) {
    loop {
        let unasked = {
            let asked = host.popups().asked.borrow();
            let shown_popups = host.popups().shown_popups.borrow();
            let wanted = |id| asked.as_slice().iter().any(|show| show.id == id);
            let mut on_top = shown_popups.iter().rev().map(|shown_popup| shown_popup.id);
            on_top.find(|id| !wanted(*id))
        };
        let Some(popup) = unasked else {
            return;
        };
        take(host, popup, failure);
    }
}

/// Popup `id` leaves the screen and lets go of what it held, and the renderer of its surface.
fn take(host: &impl PopupHost, id: PopupId, failure: &mut FirstPanic) {
    let taken = {
        let mut shown_popups = host.popups().shown_popups.borrow_mut();
        let at = shown_popups
            .iter()
            .position(|shown_popup| shown_popup.id == id);
        at.map(|at| shown_popups.remove(at))
    };
    let Some(taken) = taken else {
        return;
    };
    host.hide_popup(&taken.native, failure);
    if taken.told.is_some() {
        let release = PopupSurfaceChange::Release;
        failure.contain(|| host.delivery().dispatch_popup_surface(id, release));
    }
    // What the handler was still to hear may run here.
    failure.contain(|| host.release_popup(taken.native));
}
