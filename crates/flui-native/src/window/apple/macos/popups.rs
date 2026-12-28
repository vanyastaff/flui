//! A window's popups in panels of their own (ADR-0536 §5, §6, §8, §9): each a child window at the
//! level of a menu, at the place the frame gave its page, which never becomes key, so the keyboard
//! stays with its window.
//!
//! When each opens, moves and goes is the rule of every host that places popups itself
//! (`window::popups`). They are settled at a turn of the main queue, between two methods of the
//! handler. AppKit has no grab that names a press outside every window: a monitor of the presses
//! other applications get, and what AppKit says as its menus open and the application is left,
//! stand for one ([`PressesElsewhere`]).

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use block2::RcBlock;
use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{FrameStamp, PopupId};
use flui_platform::popup::{PopupArea, PopupCommand, PopupDismissal, PopupShow};
use flui_platform::{FramePacing, SurfaceTarget, SwapChainStatistics};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSApplicationDidResignActiveNotification, NSEvent, NSEventMask, NSPopUpMenuWindowLevel,
    NSWindowOrderingMode,
};
use objc2_foundation::{
    NSNotificationCenter, NSNotificationName, NSPoint, NSRect, NSSize, ns_string,
};
use raw_window_handle::{
    AppKitDisplayHandle, AppKitWindowHandle, DisplayHandle, HandleError, HasDisplayHandle,
    HasWindowHandle, RawDisplayHandle, RawWindowHandle, WindowHandle,
};

use super::{FluiWindow, MacOSWindow, MainWeakWindow, primary_screen_height};
use crate::owner::apple::macos::observation::Observation;
use crate::owner::apple::macos::popup_view::{FluiPopupPanel, FluiPopupView, create_panel};
use crate::owner::apple::macos::{WindowRegistry, bounds_of, exec_async_on_owner, owner_queue};
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::window_delivery::{NativeFate, Retirement, WindowDelivery};
use crate::window::apple::MainRetainedView;
use crate::window::apple::geometry::frame::top_left_of_frame;
use crate::window::apple::geometry::popup::{self, device_point, frame_of, in_points};
use crate::window::popups::{self, Placed, PopupHost};

/// What a window holds of its popups.
#[derive(Default)]
pub(super) struct Popups {
    all: popups::Popups<Rc<PopupPanel>>,
    /// Whether a turn of the main queue is on its way to settle them.
    owed: std::cell::Cell<bool>,
    /// While one is on the screen.
    elsewhere: RefCell<Option<PressesElsewhere>>,
}

impl MacOSWindow {
    /// The window takes a command about a popup.
    pub(super) fn ask_popup(&self, command: PopupCommand) {
        popups::ask(self, command);
    }

    /// Something of the window changed, which its popups follow.
    pub(super) fn popups_follow(&self) {
        if self.popups.all.is_shown() {
            self.owe_popups();
        }
    }

    /// The window closes, and its popups before it.
    pub(super) fn close_popups(&self, failure: &mut FirstPanic) {
        popups::take_all(self, failure);
        drop(self.popups.elsewhere.take());
    }

    /// The window leaves the screen, and its popups before it.
    pub(super) fn take_popups(&self, failure: &mut FirstPanic) {
        popups::take_all(self, failure);
    }

    /// Keep the popups out of captures as the window is.
    pub(super) fn exclude_popups_from_capture(&self) {
        for popup in self.popups.all.natives() {
            popup.panel.setSharingType(self.ns_window.sharingType());
        }
    }

    /// Where a popup of the window may go.
    pub(super) fn popup_area(&self) -> PopupArea {
        let displays = self.displays.get().map(|displays| displays.published());
        displays
            .zip(self.content_top_left())
            .map_or(PopupArea::Inside, |(displays, content)| {
                popup::popup_area(&displays, content)
            })
    }

    /// Where the content starts, in points down from the top left of the desktop.
    fn content_top_left(&self) -> Option<Point<f64>> {
        let content = (self.ns_window).contentRectForFrameRect(self.ns_window.frame());
        top_left_of_frame(bounds_of(content), primary_screen_height(self.main)?)
    }

    fn settle_popups(self: &Rc<Self>) {
        self.popups.owed.set(false);
        let window = Rc::downgrade(self);
        self.delivery.between_methods(move || {
            if let Some(window) = window.upgrade() {
                let mut failure = FirstPanic::new();
                popups::settle(&*window, &mut failure);
                if !window.popups.all.is_shown() {
                    drop(window.popups.elsewhere.take());
                }
                failure.resume();
            }
        });
    }

    /// A menu ends the hold of the pointer a window of the application has, this one or another:
    /// a pointer held in place would not reach it.
    fn free_the_pointer(&self) {
        for window in self.registry.walk() {
            if let Some(window) = Self::among(&*window)
                && window.let_pointer_go()
            {
                window.publish_state();
            }
        }
    }

    /// The frame AppKit is given for `surface`, in device pixels of the desktop.
    fn popup_frame(&self, surface: Bounds<i32>) -> Option<NSRect> {
        let area = in_points(surface, self.state.borrow().scale_factor);
        let Bounds { origin, size } = frame_of(area, primary_screen_height(self.main)?);
        Some(NSRect::new(
            NSPoint::new(origin.x, origin.y),
            NSSize::new(size.width, size.height),
        ))
    }
}

/// The user pressed where no window of FLUI's hears it as a press: the menus of every window of
/// `windows` go at the owner's turn.
pub(super) fn pressed_outside_popups(windows: &WindowRegistry) {
    for window in windows.walk() {
        if let Some(window) = MacOSWindow::among(&*window)
            && window.popups.all.press_outside()
        {
            window.owe_popups();
        }
    }
}

impl PopupHost for MacOSWindow {
    type Native = Rc<PopupPanel>;

    fn popups(&self) -> &popups::Popups<Rc<PopupPanel>> {
        &self.popups.all
    }

    fn delivery(&self) -> &WindowDelivery {
        &self.delivery
    }

    fn is_on_screen(&self) -> bool {
        !self.is_closed() && self.read_flags().is_shown()
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn owe_popups(&self) {
        if self.popups.owed.replace(true) {
            return;
        }
        let window = self.redraw().window();
        exec_async_on_owner(owner_queue(), move || {
            if let Some(window) = window.upgrade() {
                window.settle_popups();
            }
        });
    }

    fn content(&self) -> Option<(Point<i32>, DevicePixelRatio)> {
        let scale = self.state.borrow().scale_factor;
        Some((device_point(self.content_top_left()?, scale)?, scale))
    }

    /// The window server blends every window.
    fn blends_popups(&self) -> bool {
        true
    }

    fn open_popup(&self, show: &PopupShow, placed: Placed) -> Option<(Rc<PopupPanel>, bool)> {
        // Before there is a panel to forget: what hears of it may close this window, or panic.
        self.free_the_pointer();
        if !self.is_on_screen() {
            return None;
        }
        let frame = self.popup_frame(placed.surface)?;
        let popup = PopupPanel::try_new(self, show.id, frame, placed.page)?;
        popup.panel.setSharingType(self.ns_window.sharingType());
        if self.popups.elsewhere.borrow().is_none() {
            let listening = PressesElsewhere::listen(self.redraw().window());
            *self.popups.elsewhere.borrow_mut() = Some(listening);
        }
        // SAFETY: two live windows of this thread. A child is shown as it is added, and takes the
        // level of its parent.
        unsafe {
            (self.ns_window).addChildWindow_ordered(&popup.panel, NSWindowOrderingMode::Above);
        }
        popup.panel.setLevel(NSPopUpMenuWindowLevel);
        // On a display of another scale AppKit gave the layer that one as the panel was shown.
        popup.view.keep_scale();
        Some((Rc::new(popup), true))
    }

    fn move_popup(&self, popup: &Rc<PopupPanel>, placed: Placed) -> bool {
        let Some(frame) = self.popup_frame(placed.surface) else {
            return false;
        };
        popup.panel.setFrame_display(frame, false);
        popup.view.place(self.page_in_points(placed.page));
        true
    }

    /// The user alone takes one away, by a press outside (`Popups::press_outside`).
    fn taken_away(&self, _: &Rc<PopupPanel>) -> Option<PopupDismissal> {
        None
    }

    fn popup_target(&self, popup: &Rc<PopupPanel>) -> Arc<dyn SurfaceTarget> {
        // SAFETY: the view of a live popup.
        let view = unsafe { MainRetainedView::retain(popup.view_ptr()) };
        Arc::new(PopupTarget {
            view,
            popup: popup.gone.clone(),
            window: self.delivery.retirement(),
        })
    }

    fn hide_popup(&self, popup: &Rc<PopupPanel>, failure: &mut FirstPanic) {
        popup.view.leave();
        // A child still on the screen would come back with its parent.
        self.ns_window.removeChildWindow(&popup.panel);
        popup.panel.orderOut(None);
        failure.contain(|| self.view.popup_closed(popup.id));
    }

    fn release_popup(&self, popup: Rc<PopupPanel>) {
        // A renderer that draws inside a method of the handler lets go of the surface as that method
        // returns, so the panel under it goes after.
        self.delivery.between_methods(move || popup.end());
    }
}

impl MacOSWindow {
    fn page_in_points(&self, page: Bounds<i32>) -> Bounds<f64> {
        in_points(page, self.state.borrow().scale_factor)
    }
}

/// The AppKit window of a popup.
pub(crate) struct PopupPanel {
    id: PopupId,
    panel: Retained<FluiPopupPanel>,
    view: Retained<FluiPopupView>,
    /// What the targets of its surface read; started before the panel is let go of.
    gone: Retirement,
}

impl PopupPanel {
    /// A popup of `window` over `frame`, hidden.
    fn try_new(
        window: &MacOSWindow,
        id: PopupId,
        frame: NSRect,
        page: Bounds<i32>,
    ) -> Option<Self> {
        let registry = Rc::downgrade(&window.registry);
        let pressed_outside = move || {
            if let Some(windows) = registry.upgrade() {
                pressed_outside_popups(&windows);
            }
        };
        let view = FluiPopupView::create(
            &window.view,
            id,
            (
                NSRect::new(NSPoint::new(0.0, 0.0), frame.size),
                window.page_in_points(page),
            ),
            window.state.borrow().scale_factor,
            pressed_outside,
            window.main,
        );
        let Some(panel) = create_panel(frame, &view, window.main) else {
            tracing::warn!("AppKit made no panel for a popup");
            return None;
        };
        Some(Self {
            id,
            panel,
            view,
            gone: Retirement::default(),
        })
    }

    fn view_ptr(&self) -> *mut AnyObject {
        Retained::as_ptr(&self.view).cast_mut().cast()
    }

    /// Let go of the panel, or keep its view for a renderer that did not let go of its surface.
    fn end(&self) {
        self.gone.start();
        if self.gone.settle() == NativeFate::Keep {
            #[expect(
                clippy::mem_forget,
                reason = "a raster thread that did not answer may still present to the view's layer (ADR-0305 §9)"
            )]
            std::mem::forget(Retained::clone(&self.view));
        }
    }
}

/// `NSMenuDidBeginTrackingNotification`, which AppKit posts for each menu as it opens, one of the
/// menu bar included.
fn menu_opened() -> &'static NSNotificationName {
    ns_string!("NSMenuDidBeginTrackingNotification")
}

/// What tells of a press that no window of the application hears, while it is held: one in another
/// application, one on a window that AppKit made in this one, one that opens a menu of AppKit's, and
/// the application left by the keyboard.
struct PressesElsewhere {
    monitors: [Option<Retained<AnyObject>>; 2],
    _notices: [Observation; 2],
}

impl PressesElsewhere {
    /// Take the menus of every window away, at each, as long as `window` is there to name them.
    fn listen(window: Arc<MainWeakWindow>) -> Self {
        let tell = move || {
            if let Some(window) = window.upgrade() {
                pressed_outside_popups(&window.registry);
            }
        };
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: AppKit's immutable notification-name constant.
        let left = unsafe { NSApplicationDidResignActiveNotification };
        let notices = [left, menu_opened()].map(|name| {
            let after_panic = AfterPanic::Answer(|()| ());
            Observation::new(center.clone(), name, after_panic, tell.clone())
        });
        // Copies of the events that go to other applications; a press of a mouse needs no
        // permission of the user.
        let tell_here = tell.clone();
        let elsewhere = RcBlock::new(move |_: NonNull<NSEvent>| {
            let after_panic = AfterPanic::Answer(|()| ());
            os_entry("the monitor of presses elsewhere", (), after_panic, &tell);
        });
        // A frame AppKit draws in a window of its own, as over a window in full screen, or a dialog.
        let here = RcBlock::new(move |event: NonNull<NSEvent>| {
            let after_panic = AfterPanic::Answer(|()| ());
            os_entry("the monitor of presses here", (), after_panic, || {
                // SAFETY: AppKit lends the handler a live event for the call.
                if !is_for_a_window_of_ours(unsafe { event.as_ref() }) {
                    tell_here();
                }
            });
            event.as_ptr()
        });
        let presses =
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        Self {
            monitors: [
                NSEvent::addGlobalMonitorForEventsMatchingMask_handler(presses, &elsewhere),
                // SAFETY: the handler answers the event it was lent.
                unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(presses, &here) },
            ],
            _notices: notices,
        }
    }
}

/// Whether `event` goes to a window that hears of its own presses.
fn is_for_a_window_of_ours(event: &NSEvent) -> bool {
    let window = MainThreadMarker::new().and_then(|main| event.window(main));
    window.is_some_and(|window| {
        window.downcast_ref::<FluiWindow>().is_some()
            || window.downcast_ref::<FluiPopupPanel>().is_some()
    })
}

impl Drop for PressesElsewhere {
    fn drop(&mut self) {
        for monitor in self.monitors.iter_mut().filter_map(Option::take) {
            // SAFETY: the token is the monitor AppKit returned.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// What a renderer draws a popup's page through. A popup's frames are paced by its window's.
struct PopupTarget {
    view: MainRetainedView,
    popup: Retirement,
    window: Retirement,
}

impl PopupTarget {
    /// The view, on the main thread, while the popup is there.
    fn live_view(&self) -> Result<NonNull<std::ffi::c_void>, HandleError> {
        let main = MainThreadMarker::new().ok_or(HandleError::Unavailable)?;
        if self.popup.is_retired() || self.window.is_retired() {
            return Err(HandleError::Unavailable);
        }
        self.view.view(main).ok_or(HandleError::Unavailable)
    }
}

impl HasWindowHandle for PopupTarget {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = AppKitWindowHandle::new(self.live_view()?);
        // SAFETY: the target keeps the view alive, so it outlives every handle borrowed from the
        // target and every surface made while the target lives.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(handle)) })
    }
}

impl HasDisplayHandle for PopupTarget {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.live_view()?;
        let handle = RawDisplayHandle::AppKit(AppKitDisplayHandle::new());
        // SAFETY: an AppKit display handle carries no pointer.
        Ok(unsafe { DisplayHandle::borrow_raw(handle) })
    }
}

impl SurfaceTarget for PopupTarget {
    /// The compositor, so that no present waits for a popup of its own.
    fn frame_pacing(&self) -> FramePacing {
        FramePacing::Compositor
    }

    fn pre_present_notify(&self, _: Option<FrameStamp>, _: SwapChainStatistics) {}

    fn keep_past_close(&self) {
        let _first = self.popup.keep_past_close();
    }
}
