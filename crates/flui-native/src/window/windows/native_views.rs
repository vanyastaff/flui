//! The native views of a Win32 window (ADR-0577 §4): visuals of `DirectComposition` under FLUI's,
//! in the one tree of the window ([`Composition`]).
//!
//! The thread that presents a frame has the views stand where the frame shows them
//! ([`WindowViews::settle`]). The window's owner makes them, and hands each what the user does over
//! it: the system finds FLUI's window there, for a visual is no window.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{DevicePoint, Point, Size};
use flui_foundation::panic::FirstPanic;
use flui_platform::input::regions::{DeviceInputRegion, InputRegionKind};
use flui_platform::native_view::{
    NativeContainer, NativeViewCommand, NativeViewError, NativeViewEvent, NativeViewHost,
    NativeViewLayer, NativeViewMessage, NativeViewPlacement, NativeViewPlaces,
    NativeViewTransforms, NativeViews,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionVisual};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, IsChild, WM_APP, WM_POINTERLEAVE, WM_SETCURSOR,
};

use super::layers::{Composition, HandedVisual, LayerComposer, device_of_handles};
use super::proc::{WindowContext, WindowPost};
use crate::input::view_routes::{PointerKey, PointerStep, Route, ViewRoutes, Whose};
use crate::owner::panic_boundary::contain_owner_callback;
use crate::owner::signal::WindowWake;
use crate::owner::windows::{PointerNews, WindowRef};

/// Posted by a window whose native views are to be brought up to date
/// ([`WindowContext::follow_native_views`]).
pub(crate) const FOLLOW_NATIVE_VIEWS: u32 = WM_APP + 8;

/// What a window holds of its native views.
pub(crate) struct WindowViews {
    composition: Arc<Composition>,
    views: NativeViews<Rc<ViewContainer>>,
    post: WindowPost,
    /// The device the containers are of, made with the first view.
    device: OnceCell<IDCompositionDevice>,

    routes: RefCell<ViewRoutes>,
    /// The mouse, by whichever name it came last.
    mouse: Cell<Option<PointerKey>>,
    /// The view that has the keyboard, as its source told or the page had it.
    keyboard: Cell<Option<NativeViewId>>,
    /// The window of a view's that had the keyboard as FLUI's window stopped being the active one.
    waits_for_keyboard: Cell<Option<HWND>>,
}

/// The visual a view's source fills.
pub(crate) struct ViewContainer {
    id: NativeViewId,
    visual: IDCompositionVisual,
}

/// The native views of a window `hwnd` as the frames of it place them, on `composer`.
pub(crate) fn composition_of(hwnd: HWND, composer: Arc<LayerComposer>) -> Arc<Composition> {
    let layer = NativeViewLayer::new(NativeViewTransforms::Affine);
    Composition::new(hwnd, Arc::new(NativeViewPlaces::new(layer)), composer)
}

impl WindowViews {
    pub(crate) fn new(composition: Arc<Composition>, post: WindowPost) -> Self {
        Self {
            views: NativeViews::new(Arc::clone(composition.places())),
            composition,
            post,
            device: OnceCell::new(),

            routes: RefCell::default(),
            mouse: Cell::new(None),
            keyboard: Cell::new(None),
            waits_for_keyboard: Cell::new(None),
        }
    }

    pub(crate) fn composer(&self) -> &Arc<LayerComposer> {
        self.composition.composer()
    }

    fn are_held(&self) -> bool {
        self.composition.places().layer().is_some()
    }

    /// What the containers were given is on the screen from now on.
    fn commit(&self) {
        if let Some(device) = self.device.get() {
            // SAFETY: a call on the device of this thread.
            if let Err(error) = unsafe { device.Commit() } {
                tracing::warn!(%error, "DirectComposition did not take a native view's change");
            }
        }
    }

    fn device(&self) -> windows::core::Result<&IDCompositionDevice> {
        if let Some(device) = self.device.get() {
            return Ok(device);
        }
        let device = device_of_handles()?;
        Ok(self.device.get_or_init(|| device))
    }

    /// The point `at` of the window in the view `id`, where the frame on the screen has it.
    fn position_in(&self, id: NativeViewId, at: DevicePoint) -> Option<Point<f64>> {
        let seen = self.composition.places().seen();
        let onto_the_view = seen.of(id)?.transform.try_inverse()?;
        let (x, y) = onto_the_view.transform_point(f64::from(at.x), f64::from(at.y));
        Some(Point::new(x, y))
    }
}

/// Logs what a source's code panicked with, whose view went down: nothing of it is the window's.
fn contain(failure: FirstPanic) {
    contain_owner_callback(|| failure.resume());
}

/// The view a press at `at` belongs to.
fn view_at(regions: &[DeviceInputRegion], at: DevicePoint) -> Option<NativeViewId> {
    regions.iter().find_map(|region| match region.kind() {
        InputRegionKind::NativeView(view) if region.contains(at) => Some(view),
        _ => None,
    })
}

/// Where the mouse is in the window `hwnd`.
fn cursor_in(hwnd: HWND) -> Option<DevicePoint> {
    let mut at = POINT::default();
    // SAFETY: `at` is a stack local the calls write and read.
    let is_known =
        unsafe { GetCursorPos(&raw mut at).is_ok() && ScreenToClient(hwnd, &raw mut at).as_bool() };
    is_known.then(|| DevicePoint::new(at.x, at.y))
}

impl WindowContext {
    fn native_views_in(&self, hwnd: HWND) -> OnWindow<'_> {
        OnWindow {
            context: self,
            hwnd,
        }
    }

    pub(super) fn ask_native_view(&self, hwnd: HWND, command: NativeViewCommand) {
        (self.native_views.views).ask(&self.native_views_in(hwnd), command);
    }

    /// [`FOLLOW_NATIVE_VIEWS`] arrived.
    pub(super) fn follow_native_views(&self) {
        let post = &self.native_views.post;
        post.taken();
        let window = WindowRef::new(HWND(post.hwnd as *mut _), self.identity);
        self.delivery.between_methods(move || {
            window.with_context("follow the native views", |context| {
                let mut failure = FirstPanic::new();
                let host = context.native_views_in(window.hwnd());
                context.native_views.views.follow(&host, &mut failure);
                context.native_views.commit();
                contain(failure);
            });
        });
    }

    /// Something of the window changed: a view that goes waits for no frame of a window that shows
    /// none.
    pub(super) fn native_views_follow(&self) {
        if self.native_views.are_held() && !self.snapshot.presents_frames() {
            self.native_views.post.ask();
        }
    }

    /// The window closes, and its views before its surface.
    pub(super) fn close_native_views(&self, hwnd: HWND) {
        let mut failure = FirstPanic::new();
        let host = self.native_views_in(hwnd);
        self.native_views.views.close(&host, &mut failure);
        contain(failure);
    }

    /// The window moved on the screen, which its visuals have no way to see.
    pub(super) fn native_views_moved(&self, hwnd: HWND) {
        self.native_views
            .views
            .window_moved(&self.native_views_in(hwnd));
    }

    /// The window has another ground.
    pub(super) fn recolor_native_views(&self) {
        let held = &self.native_views;
        // Made for the first view, whose source may let the window hear of it before it is held.
        if held.device.get().is_some() {
            held.composition.recolor(self.ground());
        }
    }

    /// Answers [`WindowChrome::whose_pointer`](crate::owner::windows::WindowChrome::whose_pointer).
    pub(super) fn whose_pointer(&self, news: &PointerNews) -> Route {
        let held = &self.native_views;
        if news.pointer.is_mouse() {
            held.mouse.set(Some(news.pointer));
        }
        // A locked pointer is over nothing.
        let at = news.at.filter(|_| !self.is_locked());
        let over = at.and_then(|at| view_at(self.input_regions.borrow().sent(), at));
        let mut routes = held.routes.borrow_mut();
        routes.step(news.pointer, news.step, over.into())
    }

    /// Answers [`WindowChrome::shares_contacts`](crate::owner::windows::WindowChrome::shares_contacts).
    pub(super) fn shares_contacts(&self) -> bool {
        self.native_views.are_held() || self.native_views.routes.borrow().are_shared()
    }

    fn is_locked(&self) -> bool {
        self.cursor_grab() == flui_platform::CursorGrab::Locked
    }

    /// Answers [`WindowChrome::tell_views`](crate::owner::windows::WindowChrome::tell_views).
    pub(super) fn tell_views(
        &self,
        hwnd: HWND,
        news: &PointerNews,
        Route { to, left }: Route,
    ) -> Option<LRESULT> {
        let is_mouse = news.pointer.is_mouse();
        let at = news.at.or_else(|| cursor_in(hwnd).filter(|_| is_mouse));
        if let Some(Whose::View(view)) = left {
            self.tell_it_left(hwnd, view, news, at);
        }
        if let Whose::View(view) = to {
            return self.tell_view(hwnd, view, (news.message, news.wparam, news.lparam), at);
        }
        let is_a_press = to == Whose::Page && news.step == PointerStep::Presses;
        if is_a_press && self.native_views.are_held() && focus_in(hwnd).is_some() {
            self.bring_the_keyboard_to_the_page(hwnd);
        }
        let is_numbered = matches!(news.pointer, PointerKey::NumberedMouse(_));
        if to == Whose::Page && is_numbered && news.step != PointerStep::Loses {
            let knew_it = self.native_views.routes.borrow_mut().end_the_mouse();
            if let Some(view) = knew_it {
                self.tell_view(hwnd, view, (WM_MOUSELEAVE, WPARAM(0), LPARAM(0)), at);
            }
        }
        None
    }

    /// The user pressed on the page while a view had the keyboard, which the system leaves where
    /// it is.
    fn bring_the_keyboard_to_the_page(&self, hwnd: HWND) {
        // SAFETY: FLUI's window, of this thread; a stale handle fails the call.
        let _ = unsafe { SetFocus(Some(hwnd)) };
        self.native_views.keyboard.set(None);
        let host = self.native_views_in(hwnd);
        (self.native_views.views).keyboard_moved(&host, |_| false);
    }

    /// `view` had the pointer of `news` until now.
    fn tell_it_left(
        &self,
        hwnd: HWND,
        view: NativeViewId,
        news: &PointerNews,
        at: Option<DevicePoint>,
    ) {
        let message = match news.pointer {
            PointerKey::Mouse => (WM_MOUSELEAVE, WPARAM(0), LPARAM(0)),
            PointerKey::NumberedMouse(_) | PointerKey::Contact(_) => {
                (WM_POINTERLEAVE, news.wparam, news.lparam)
            }
        };
        self.tell_view(hwnd, view, message, at);
    }

    /// Hands `view` a message; its answer, `None` for the default procedure's. A panic of the
    /// view's code ends here: it is taken down, and the window hears of it.
    fn tell_view(
        &self,
        hwnd: HWND,
        view: NativeViewId,
        (number, wparam, lparam): (u32, WPARAM, LPARAM),
        at: Option<DevicePoint>,
    ) -> Option<LRESULT> {
        let held = &self.native_views;
        let position = at.and_then(|at| held.position_in(view, at));
        let message = NativeViewMessage::new(number, wparam.0, lparam.0, position);
        let mut failure = FirstPanic::new();
        let host = self.native_views_in(hwnd);
        let answer = held.views.message(&host, view, &message, &mut failure);
        held.commit();
        contain(failure);
        answer.map(LRESULT)
    }

    /// The system asks which cursor to show: `Some` where a view under the mouse set one.
    pub(super) fn view_sets_cursor(
        &self,
        hwnd: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let held = &self.native_views;
        if !held.are_held() || self.is_locked() {
            return None;
        }
        let at = cursor_in(hwnd)?;
        let over = view_at(self.input_regions.borrow().sent(), at);
        let mouse = held.mouse.get().unwrap_or(PointerKey::Mouse);
        let whose = (held.routes.borrow_mut())
            .step(mouse, PointerStep::Asks, over.into())
            .to;
        let Whose::View(view) = whose else {
            return None;
        };
        self.tell_view(hwnd, view, (WM_SETCURSOR, wparam, lparam), Some(at))
            .filter(|answer| answer.0 != 0)
    }

    /// The window stops being the active one, or is about to be it again: a view that has the
    /// keyboard, or got it meanwhile, has it again with the activation.
    pub(super) fn keep_the_views_keyboard(&self, hwnd: HWND) {
        if let Some(view) = focus_in(hwnd) {
            self.native_views.waits_for_keyboard.set(Some(view));
        }
    }

    /// The window is the active one again, and the default procedure brought the keyboard to it.
    pub(super) fn give_the_views_the_keyboard(&self, hwnd: HWND) {
        let view = self.native_views.waits_for_keyboard.take();
        if let Some(view) = view.filter(|view| is_in(hwnd, *view)) {
            // SAFETY: plain handles; one that went since fails the call.
            let _ = unsafe { SetFocus(Some(view)) };
        }
    }
}

/// Whether `child` is a window in `hwnd`.
fn is_in(hwnd: HWND, child: HWND) -> bool {
    // SAFETY: a plain query, which a stale handle answers false.
    unsafe { IsChild(hwnd, child) }.as_bool()
}

/// The window in `hwnd` that has the keyboard.
fn focus_in(hwnd: HWND) -> Option<HWND> {
    // SAFETY: a plain query of this thread's focus.
    let focused = unsafe { GetFocus() };
    is_in(hwnd, focused).then_some(focused)
}

/// A window with its handle, which its context does not hold.
struct OnWindow<'a> {
    context: &'a WindowContext,
    hwnd: HWND,
}

impl NativeViewHost for OnWindow<'_> {
    type Container = Rc<ViewContainer>;

    fn open_container(
        &self,
        view: NativeViewId,
        _size: Size<f64>,
    ) -> Result<Rc<ViewContainer>, NativeViewError> {
        let refused = |error: &dyn std::fmt::Display| NativeViewError::Platform(error.to_string());
        let held = &self.context.native_views;
        // SAFETY: a call on the device of this thread.
        let visual = (held.device())
            .and_then(|device| unsafe { device.CreateVisual() })
            .map_err(|error| refused(&error))?;
        (held.composition)
            .hold(view, HandedVisual::of(&visual), self.context.ground())
            .map_err(|error| refused(&error))?;
        Ok(Rc::new(ViewContainer { id: view, visual }))
    }

    fn native(&self, held: &Rc<ViewContainer>) -> NativeContainer {
        let device = self.context.native_views.device.get();
        let device = device.expect("BUG: the container was made with it").clone();
        NativeContainer::new((self.hwnd, device, held.visual.clone()))
    }

    /// The thread that presents did it.
    fn place(&self, _: &Rc<ViewContainer>, _: Option<&NativeViewPlacement>) {}

    fn close_container(&self, held: Rc<ViewContainer>) {
        self.take_keyboard(&held);
        self.context
            .native_views
            .routes
            .borrow_mut()
            .forget(held.id);
        self.context.native_views.composition.let_go(held.id);
    }

    fn give_keyboard(&self, held: &Rc<ViewContainer>) {
        let keyboard = &self.context.native_views.keyboard;
        if keyboard.replace(Some(held.id)) != Some(held.id) && focus_in(self.hwnd).is_some() {
            // It is another view's, which would keep it where this one takes none.
            // SAFETY: FLUI's window, of this thread; a stale handle fails the call.
            let _ = unsafe { SetFocus(Some(self.hwnd)) };
        }
        self.context.native_views.waits_for_keyboard.set(None);
    }

    fn take_keyboard(&self, held: &Rc<ViewContainer>) -> bool {
        let keyboard = &self.context.native_views.keyboard;
        if keyboard.get().is_some_and(|view| view != held.id) {
            return false;
        }
        keyboard.set(None);
        self.context.native_views.waits_for_keyboard.set(None);
        let was_there = focus_in(self.hwnd).is_some();
        if was_there {
            // SAFETY: FLUI's window, of this thread; a stale handle fails the call.
            let _ = unsafe { SetFocus(Some(self.hwnd)) };
        }
        was_there
    }

    /// `DirectComposition` tells an assistive technology of nothing, and FLUI's tree has no node of
    /// the view's yet (`docs/gaps.md`).
    fn show_to_readers(&self, _: &Rc<ViewContainer>, _: bool) {}

    /// Its source tells ([`NativeViewEvents`](flui_platform::native_view::NativeViewEvents)): what
    /// has the keyboard is a window of its own, and which view's it is the system does not say.
    fn look_for_keyboard(&self) {}

    fn scale(&self) -> f64 {
        self.context.scale.ratio().get()
    }

    fn is_on_screen(&self) -> bool {
        self.context.snapshot.presents_frames()
    }

    fn report(&self, view: NativeViewId, event: NativeViewEvent) {
        let keyboard = &self.context.native_views.keyboard;
        match event {
            NativeViewEvent::Focused => keyboard.set(Some(view)),
            NativeViewEvent::Unfocused if keyboard.get() == Some(view) => keyboard.set(None),
            _ => {}
        }
        self.context.delivery.dispatch_native_view(view, event);
    }

    fn waker(&self) -> WindowWake {
        let post = self.context.native_views.post.clone();
        Arc::new(move || post.ask())
    }
}
