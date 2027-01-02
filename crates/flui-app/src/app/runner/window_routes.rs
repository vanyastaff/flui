//! The window handler the runner opens every window with (ADR-0254 §4).
//!
//! A window is opened with its handler, before the runner has a UI runtime
//! or a presentation for it: those are built from the open window, on the
//! owner turn that opened it or, for a window whose open was deferred, on a
//! later one. So the handler, [`WindowRoutes`], answers every obligation from
//! the first call, and the runner points each obligation at the presentation
//! once it exists (`route_*`). Nothing that arrives in between is lost:
//!
//! - every input, the capability snapshot first, is kept in order and
//!   answered with the deferred form of its result (its outcome is not known
//!   yet); the input route hears them all, in order, when it is set, so a
//!   press the user made while the presentation was being built is not cut
//!   off from its release;
//! - a state change, a frame request and a surface change are kept, the
//!   newest of each, and handed to their route when it is set: a state
//!   change carries no payload, a frame request is answered by one frame
//!   (the platform was told `Declined` when it asked, since nothing ran
//!   then), and the newest surface change is the surface the window needs (a
//!   lost `Rebuild` would leave it blank);
//! - a frame request that reaches its route is answered by the route, which
//!   alone knows whether a frame ran for it;
//! - a close request keeps the window open for now and is remembered: the
//!   close route is asked once when it is set, and its `Close` closes the
//!   window;
//! - `closed` is kept, and the close route runs at once when it is set, so a
//!   window that closed while the runner was building its presentation still
//!   retires it.
//!
//! Each route is called with no borrow of the routes held, so it may set
//! another route, close the window or open one.

use flui_foundation::panic::catch;
use flui_foundation::{NativeViewId, PopupId, PressId};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use flui_platform::menu::{MenuBarEvent, MenuEntryId};
use flui_platform::native_view::NativeViewEvent;
use flui_platform::popup::{PopupEvent, PopupSurfaceChange};
use flui_platform::transfer::drag::OsDragRequest;
use flui_platform::{
    CloseDecision, DispatchEventResult, FrameRequest, FrameRequestOutcome, PlatformInput,
    PlatformWindow, SurfaceChange, WindowHandler, WindowId,
};

use flui_native::HostWindow;

use super::host::APP_RUNTIME;
use super::terminal::contained;

type Route<A, R> = Box<dyn FnMut(A) -> R>;

/// One route: taken out for its call, put back unless a new one was set
/// meanwhile.
struct Slot<A, R>(RefCell<Option<Route<A, R>>>);

impl<A, R> Default for Slot<A, R> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<A, R> Slot<A, R> {
    fn set(&self, route: Route<A, R>) {
        let replaced = self.0.replace(Some(route));
        drop(replaced);
    }

    /// A route is set and not out for a call.
    fn is_set(&self) -> bool {
        self.0.borrow().is_some()
    }

    /// Call the route with `argument`, with no borrow of the slot held;
    /// `None` while none is set.
    ///
    /// The route goes back afterwards, a panicking one included, so the next
    /// call still reaches the presentation; a route set while it ran wins, and
    /// the one that ran is dropped then, or kept out of the failure when it
    /// panicked. The panic resumes to the window, which contains it.
    fn call(&self, argument: A) -> Option<R> {
        let mut route = self.0.borrow_mut().take()?;
        let outcome = catch(|| route(argument));
        let displaced = {
            let mut slot = self.0.borrow_mut();
            if slot.is_none() {
                *slot = Some(route);
                None
            } else {
                Some(route)
            }
        };
        match outcome {
            Ok(result) => {
                drop(displaced);
                Some(result)
            }
            Err(payload) => {
                // Destroyed under containment; the route's failure stays the
                // one resumed (ADR-0281 §3).
                flui_foundation::panic::drop_contained(displaced);
                payload.raise()
            }
        }
    }
}

/// What arrived before its route was set, handed to the route when it is.
#[derive(Default)]
struct PendingArrivals {
    /// Every input, in order, with no bound on their number: a bound would
    /// drop input, and a release that is dropped leaves its press held for
    /// good. What bounds them is how long a window is without its input
    /// route, which is one owner turn at most:
    ///
    /// - the window's capability snapshot is always held, since the platform
    ///   delivers it inside the call that opens the window;
    /// - the main window and the Android, iOS, web and direct windows get
    ///   their route in the call that opens them, or, opened from inside an
    ///   owner turn, by the end of that turn;
    /// - a window opened through `Windows` is opened and installed by one
    ///   drain, so it gets its route by the end of that owner turn. Only a
    ///   placement read that has not answered splits the two: the open then
    ///   runs at the turn that takes the read's answer and queues its
    ///   installation for the drain after it. No such window remembers a
    ///   placement yet (`opened_window_config`), so none waits;
    /// - a main window whose open the platform deferred gets its route in the
    ///   owner's next turn, which the open wakes the owner for. What the
    ///   window system delivers to the window between those two turns is
    ///   what waits here.
    ///
    /// `window_routes::tests` holds this for the paths the headless platform runs.
    inputs: VecDeque<WindowInput>,
    /// A state change is owed.
    state_changed: bool,
    /// The newest frame request.
    frame: Option<FrameRequest>,
    /// The newest surface change.
    surface: Option<SurfaceChange>,
    /// System Back requests, platform-shell location requests, and predictive-back
    /// gestures held in one causal FIFO queue before their routes are set or
    /// while a navigation route is running.
    navigation: VecDeque<HeldNavigation>,
    /// Reports of popups the route was not there for, in order: one the host
    /// makes from inside the route, and none before the route is first set,
    /// since a popup is shown by what the presentation mounts. What bounds them
    /// is how long the route is out: the one call it is running.
    popups: VecDeque<(PopupId, PopupEvent)>,
    /// Reports of native views, held as `popups` is.
    native_views: VecDeque<(NativeViewId, NativeViewEvent)>,
    /// What the user did in the system's menu bar, held as `popups` is.
    menu_bar: VecDeque<MenuBarEvent>,
}

enum HeldNavigation {
    Back,
    Location(String),
    BackGesture(flui_platform::BackGestureEvent),
}

/// Capacity ceiling kept warm on an empty `Held` queue after a burst drains.
const MAX_IDLE_QUEUE_CAPACITY: usize = 64;

/// Reclaims excess ring capacity once a held queue has drained completely.
fn shrink_idle_queue<T>(queue: &mut VecDeque<T>) {
    if queue.is_empty() && queue.capacity() > MAX_IDLE_QUEUE_CAPACITY {
        queue.shrink_to_fit();
    }
}

/// Input of a window, with the popup of it that reported it or `None` for the window itself: one
/// queue, since a popup and its window share the order of what the user does.
type WindowInput = (Option<PopupId>, PlatformInput);

/// What follows the surfaces of a window's popups.
type PopupSurfaceRoute = Rc<dyn Fn(PopupId, PopupSurfaceChange)>;

/// The runner's handler of one window: what each obligation does, pointed at
/// the window's presentation once it exists. See the module doc.
#[derive(Default)]
pub(crate) struct WindowRoutes {
    input: Slot<WindowInput, DispatchEventResult>,
    state_changed: Slot<(), ()>,
    frame_requested: Slot<FrameRequest, FrameRequestOutcome>,
    close_requested: Slot<(), CloseDecision>,
    closed: RefCell<Option<Box<dyn FnOnce()>>>,
    /// `closed` arrived before its route.
    closed_heard: Cell<bool>,
    /// The window closed: the book no longer holds it.
    window_closed: Cell<bool>,
    /// A close request arrived before its route: asked once it is set.
    close_pending: Cell<bool>,
    surface_changed: Slot<SurfaceChange, ()>,
    back_requested: Slot<(), ()>,
    location_requested: Slot<String, ()>,
    back_gesture: Slot<flui_platform::BackGestureEvent, ()>,
    delivering_navigation: Cell<bool>,
    popup: Slot<(PopupId, PopupEvent), ()>,
    /// Shared, not taken out for a call: a popup may lose its surface from inside the call that
    /// gives another one its own, and is destroyed as this returns.
    popup_surface: RefCell<Option<PopupSurfaceRoute>>,
    native_view: Slot<(NativeViewId, NativeViewEvent), ()>,
    menu_bar: Slot<MenuBarEvent, ()>,
    menu_entry: Slot<MenuEntryId, bool>,
    lift: Slot<PressId, Option<OsDragRequest>>,
    pending_arrivals: RefCell<PendingArrivals>,
}

impl WindowRoutes {
    /// Routes that point nowhere yet.
    pub(crate) fn new() -> Rc<Self> {
        Rc::default()
    }

    /// The routes the runner opened `window` with.
    ///
    /// # Panics
    ///
    /// For a window the runner did not open with routes, or one that already
    /// let go of them: a route set there would never be called.
    pub(crate) fn of(window: &(impl PlatformWindow + ?Sized)) -> Rc<Self> {
        let id = window.id();
        let routes = APP_RUNTIME.with(|slot| slot.borrow().window_routes(id));
        // A unit test's window double was never opened and calls no handler:
        // routes set on it are never called, which is what such a test means.
        #[cfg(test)]
        let routes = routes.or_else(|| Some(Self::new()));
        routes.expect("BUG: the runner opens every window it routes with `WindowRoutes`, adopted")
    }

    /// Record that `window` was opened with these routes, so [`Self::of`]
    /// finds them and the loop reaches every window it opened until it
    /// closes. The runner keeps no strong reference to the routes: the window
    /// holds its handler and drops it when it closes.
    pub(crate) fn adopt(self: &Rc<Self>, window: &Rc<dyn HostWindow>) {
        let weak = Rc::downgrade(self);
        let window = Rc::clone(window);
        let closed = APP_RUNTIME.with(|slot| slot.borrow_mut().adopt_window_routes(window, weak));
        super::discard_contained(|| drop(closed));
    }

    /// Route the input of the window and of its popups; the input heard before goes first, in order.
    pub(crate) fn route_input(
        &self,
        mut route: impl FnMut(Option<PopupId>, PlatformInput) -> DispatchEventResult + 'static,
    ) {
        self.input
            .set(Box::new(move |(popup, input)| route(popup, input)));
        self.deliver_held_inputs();
    }

    /// Hand over input of the window, or of its `popup`, or hold it while no route takes it.
    fn take_input(&self, popup: Option<PopupId>, event: PlatformInput) -> DispatchEventResult {
        // A key whose handler panicked counts as handled: the platform does
        // not act on it in the application's stead.
        let handled = DispatchEventResult::resolved(false, true);
        contained(handled, "window input", || {
            // A set route that is not out for a call (the replay of what was
            // held takes it out) hears the input now; any input that reentered
            // while it ran is drained before returning.
            if self.pending_arrivals.borrow().inputs.is_empty() && self.input.is_set() {
                let result = self
                    .input
                    .call((popup, event))
                    .expect("BUG: a set input route is there for its call");
                self.deliver_held_inputs();
                return result;
            }
            // No route yet, or input still waiting for it: kept behind that,
            // and handed over now when the route is there to take it.
            self.pending_arrivals
                .borrow_mut()
                .inputs
                .push_back((popup, event));
            self.deliver_held_inputs();
            DispatchEventResult::DEFERRED
        })
    }

    /// Hand the held input to the input route, in order. Popped one at a time
    /// with no borrow held: input that arrives while the route runs joins the
    /// end and is reached in turn; a route that panics leaves the rest held
    /// for the next input to hand over.
    fn deliver_held_inputs(&self) {
        while self.input.is_set() {
            let next = {
                let mut arrivals = self.pending_arrivals.borrow_mut();
                let next = arrivals.inputs.pop_front();
                if next.is_none() {
                    shrink_idle_queue(&mut arrivals.inputs);
                }
                next
            };
            let Some(input) = next else { break };
            let _ = self.input.call(input);
        }
    }

    /// Route the window's state changes; any owed from before or queued
    /// reentrantly while draining are delivered.
    pub(crate) fn route_state_changed(&self, mut route: impl FnMut() + 'static) {
        self.state_changed.set(Box::new(move |()| route()));
        self.deliver_held_state_changed();
    }

    fn deliver_held_state_changed(&self) {
        while self.state_changed.is_set()
            && std::mem::take(&mut self.pending_arrivals.borrow_mut().state_changed)
        {
            if self.state_changed.call(()).is_none() {
                self.pending_arrivals.borrow_mut().state_changed = true;
                break;
            }
        }
    }

    /// Route the window's frame requests. The route answers each one with
    /// what became of it: the platform asks again for work due at one instant
    /// only after a frame that ran, so a route that ran none says
    /// [`FrameRequestOutcome::Declined`]. The newest request from before is
    /// delivered; the platform was answered `Declined` when it asked, so that
    /// frame's answer has nobody to hear it.
    pub(crate) fn route_frame_requested(
        &self,
        route: impl FnMut(FrameRequest) -> FrameRequestOutcome + 'static,
    ) {
        self.frame_requested.set(Box::new(route));
        self.deliver_held_frame_requested();
    }

    fn deliver_held_frame_requested(&self) {
        while self.frame_requested.is_set() {
            let Some(request) = self.pending_arrivals.borrow_mut().frame.take() else {
                break;
            };
            if self.frame_requested.call(request).is_none() {
                self.pending_arrivals.borrow_mut().frame = Some(request);
                break;
            }
        }
    }

    /// Route the window's close requests. A request that arrived before the
    /// route kept the window open and is asked now, once; granted, `close`
    /// closes the window (the window system's own request was answered
    /// already, so the close is the application's command).
    #[cfg_attr(
        not(any(
            test,
            all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            )
        )),
        expect(
            dead_code,
            reason = "only the desktop window installation routes a close request"
        )
    )]
    pub(crate) fn route_close_requested(
        &self,
        mut route: impl FnMut() -> CloseDecision + 'static,
        close: impl FnOnce() + 'static,
    ) {
        self.close_requested.set(Box::new(move |()| route()));
        if self.close_pending.take() && self.close_requested.call(()) == Some(CloseDecision::Close)
        {
            close();
        }
    }

    /// Run `route` when the window has closed, in place of the route set
    /// before; at once when it closed already.
    pub(crate) fn route_closed(&self, route: impl FnOnce() + 'static) {
        if self.closed_heard.get() {
            route();
        } else {
            let replaced = self.closed.replace(Some(Box::new(route)));
            drop(replaced);
        }
    }

    /// Route the window's surface changes.
    pub(crate) fn route_surface_changed(&self, route: impl FnMut(SurfaceChange) + 'static) {
        self.surface_changed.set(Box::new(route));
        self.deliver_held_surface_changed();
    }

    fn deliver_held_surface_changed(&self) {
        while self.surface_changed.is_set() {
            let Some(change) = self.pending_arrivals.borrow_mut().surface.take() else {
                break;
            };
            if self.surface_changed.call(change).is_none() {
                self.pending_arrivals.borrow_mut().surface = Some(change);
                break;
            }
        }
    }

    /// Route the window's system Back requests; any received before the route
    /// was installed are delivered in order.
    pub(crate) fn route_back_requested(&self, mut route: impl FnMut() + 'static) {
        self.back_requested.set(Box::new(move |()| route()));
        self.deliver_held_navigation();
    }

    /// Route platform-shell location traversal requests (browser Forward /
    /// history jumps, ADR-0546); any received before the route was installed
    /// are delivered in causal FIFO order alongside Back and back-gesture events.
    pub(crate) fn route_location_requested(&self, route: impl FnMut(String) + 'static) {
        self.location_requested.set(Box::new(route));
        self.deliver_held_navigation();
    }

    /// Route live predictive-back gesture events (ADR-0547); any received
    /// before the route was installed are delivered in causal FIFO order
    /// alongside Back and location requests.
    pub(crate) fn route_back_gesture(
        &self,
        route: impl FnMut(flui_platform::BackGestureEvent) + 'static,
    ) {
        self.back_gesture.set(Box::new(route));
        self.deliver_held_navigation();
    }

    fn deliver_held_navigation(&self) {
        struct DeliveringNavigation<'a>(&'a Cell<bool>);
        impl Drop for DeliveringNavigation<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }

        if self.delivering_navigation.replace(true) {
            return;
        }
        let _delivering = DeliveringNavigation(&self.delivering_navigation);
        loop {
            let next = {
                let mut pending_arrivals = self.pending_arrivals.borrow_mut();
                let ready = match pending_arrivals.navigation.front() {
                    Some(HeldNavigation::Back) => self.back_requested.is_set(),
                    Some(HeldNavigation::Location(_)) => self.location_requested.is_set(),
                    Some(HeldNavigation::BackGesture(_)) => self.back_gesture.is_set(),
                    None => false,
                };
                if ready {
                    pending_arrivals.navigation.pop_front()
                } else {
                    shrink_idle_queue(&mut pending_arrivals.navigation);
                    None
                }
            };
            match next {
                Some(HeldNavigation::Back) => {
                    let _ = self.back_requested.call(());
                }
                Some(HeldNavigation::Location(loc)) => {
                    let _ = self.location_requested.call(loc);
                }
                Some(HeldNavigation::BackGesture(event)) => {
                    let _ = self.back_gesture.call(event);
                }
                None => break,
            }
        }
    }

    /// Route what the window system makes of the window's popups.
    pub(crate) fn route_popup(&self, mut route: impl FnMut(PopupId, PopupEvent) + 'static) {
        self.popup
            .set(Box::new(move |(id, event)| route(id, event)));
        self.deliver_held_popups();
    }

    /// Route the surfaces of the window's popups. None is there before the route: a popup is shown
    /// by what the presentation mounts.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "a page shows no popup past its canvas")
    )]
    pub(crate) fn route_popup_surface(
        &self,
        route: impl Fn(PopupId, PopupSurfaceChange) + 'static,
    ) {
        let replaced = self.popup_surface.replace(Some(Rc::new(route)));
        drop(replaced);
    }

    /// Hand the held reports to the popup route, in order, as
    /// [`Self::deliver_held_inputs`] does input.
    fn deliver_held_popups(&self) {
        while self.popup.is_set() {
            let next = {
                let mut arrivals = self.pending_arrivals.borrow_mut();
                let next = arrivals.popups.pop_front();
                if next.is_none() {
                    shrink_idle_queue(&mut arrivals.popups);
                }
                next
            };
            let Some(report) = next else { break };
            let _ = self.popup.call(report);
        }
    }

    /// Route what becomes of the window's native views.
    pub(crate) fn route_native_view(
        &self,
        mut route: impl FnMut(NativeViewId, NativeViewEvent) + 'static,
    ) {
        self.native_view
            .set(Box::new(move |(id, event)| route(id, event)));
        self.deliver_held_native_views();
    }

    fn deliver_held_native_views(&self) {
        while self.native_view.is_set() {
            let next = {
                let mut arrivals = self.pending_arrivals.borrow_mut();
                let next = arrivals.native_views.pop_front();
                if next.is_none() {
                    shrink_idle_queue(&mut arrivals.native_views);
                }
                next
            };
            let Some(report) = next else { break };
            let _ = self.native_view.call(report);
        }
    }

    /// Route the system's menu bar: what the user does there to `event`, and
    /// the question whether an entry can be chosen to `is_enabled`.
    pub(crate) fn route_menu_bar(
        &self,
        event: impl FnMut(MenuBarEvent) + 'static,
        is_enabled: impl FnMut(MenuEntryId) -> bool + 'static,
    ) {
        self.menu_bar.set(Box::new(event));
        self.menu_entry.set(Box::new(is_enabled));
        self.deliver_held_menu_bar();
    }

    /// Route the question for the drag of a press the platform lifts.
    pub(crate) fn route_lift(&self, route: impl FnMut(PressId) -> Option<OsDragRequest> + 'static) {
        self.lift.set(Box::new(route));
    }

    fn deliver_held_menu_bar(&self) {
        while self.menu_bar.is_set() {
            let next = {
                let mut arrivals = self.pending_arrivals.borrow_mut();
                let next = arrivals.menu_bar.pop_front();
                if next.is_none() {
                    shrink_idle_queue(&mut arrivals.menu_bar);
                }
                next
            };
            let Some(event) = next else { break };
            let _ = self.menu_bar.call(event);
        }
    }
}

// Every method's whole body runs under one catch (ADR-0258 §4): a panic,
// whether the application's or the routing's own, is the loop's terminal
// failure and the method answers the platform as if nothing ran, so no
// application panic reaches the OS entry that called it. A frame is the
// exception: its failure is answered `FrameRequestOutcome::Failed`.
impl WindowHandler for WindowRoutes {
    fn input(&self, event: PlatformInput) -> DispatchEventResult {
        self.take_input(None, event)
    }

    fn popup_input(&self, id: PopupId, event: PlatformInput) -> DispatchEventResult {
        self.take_input(Some(id), event)
    }

    fn state_changed(&self) {
        contained((), "window state", || {
            if self.state_changed.call(()).is_none() {
                self.pending_arrivals.borrow_mut().state_changed = true;
                return;
            }
            self.deliver_held_state_changed();
        });
    }

    fn frame_requested(&self, request: FrameRequest) -> FrameRequestOutcome {
        // A frame is the one method whose failure is not terminal: the
        // platform counts it as a frame that ran, and the next one is asked
        // for as any frame is (ADR-0258 §4).
        let ran = catch(|| {
            if let Some(outcome) = self.frame_requested.call(request) {
                self.deliver_held_frame_requested();
                return outcome;
            }
            // Answered with one frame once the route is set; nothing ran now.
            self.pending_arrivals.borrow_mut().frame = Some(request);
            FrameRequestOutcome::Declined
        });
        ran.unwrap_or_else(|payload| {
            super::terminal::contain_diagnostic(|| {
                tracing::error!(
                    panic = payload.text(),
                    "a window's frame failed; the platform asks for it again"
                );
            });
            drop(payload);
            FrameRequestOutcome::Failed
        })
    }

    fn close_requested(&self) -> CloseDecision {
        contained(CloseDecision::KeepOpen, "window close request", || {
            self.close_requested.call(()).unwrap_or_else(|| {
                // No presentation to ask yet: the window stays, and the
                // request is asked once the route is set.
                self.close_pending.set(true);
                CloseDecision::KeepOpen
            })
        })
    }

    fn closed(&self) {
        self.window_closed.set(true);
        contained((), "window closed", || {
            let route = self.closed.borrow_mut().take();
            match route {
                Some(route) => route(),
                None => self.closed_heard.set(true),
            }
        });
    }

    fn surface_changed(&self, change: SurfaceChange) {
        contained((), "window surface", || {
            if self.surface_changed.call(change).is_none() {
                self.pending_arrivals.borrow_mut().surface = Some(change);
                return;
            }
            self.deliver_held_surface_changed();
        });
    }

    fn popup_surface_changed(&self, id: PopupId, change: PopupSurfaceChange) {
        contained((), "popup surface", || {
            let route = self.popup_surface.borrow().clone();
            if let Some(route) = route {
                route(id, change);
            }
        });
    }

    fn popup(&self, id: PopupId, event: PopupEvent) {
        contained((), "window popup", || {
            self.pending_arrivals
                .borrow_mut()
                .popups
                .push_back((id, event));
            self.deliver_held_popups();
        });
    }

    fn native_view(&self, id: NativeViewId, event: NativeViewEvent) {
        contained((), "window native view", || {
            self.pending_arrivals
                .borrow_mut()
                .native_views
                .push_back((id, event));
            self.deliver_held_native_views();
        });
    }

    fn menu_bar(&self, event: MenuBarEvent) {
        contained((), "window menu bar", || {
            self.pending_arrivals.borrow_mut().menu_bar.push_back(event);
            self.deliver_held_menu_bar();
        });
    }

    fn is_menu_entry_enabled(&self, id: MenuEntryId) -> bool {
        contained(false, "window menu entry", || {
            self.menu_entry.call(id).unwrap_or(false)
        })
    }

    fn lift(&self, press: PressId) -> Option<OsDragRequest> {
        contained(None, "window lift", || self.lift.call(press).flatten())
    }

    fn back_requested(&self) {
        contained((), "window back request", || {
            self.pending_arrivals
                .borrow_mut()
                .navigation
                .push_back(HeldNavigation::Back);
            self.deliver_held_navigation();
        });
    }

    fn location_requested(&self, location: String) {
        contained((), "window location request", || {
            self.pending_arrivals
                .borrow_mut()
                .navigation
                .push_back(HeldNavigation::Location(location));
            self.deliver_held_navigation();
        });
    }

    fn back_gesture(&self, event: flui_platform::BackGestureEvent) {
        contained((), "window back gesture", || {
            self.pending_arrivals
                .borrow_mut()
                .navigation
                .push_back(HeldNavigation::BackGesture(event));
            self.deliver_held_navigation();
        });
    }
}

/// The windows the runner opened, each with the routes it was opened with:
/// the routes weak, so a window that dropped its handler leaves nothing
/// behind; the window strong until it closes, so the loop reaches a window
/// nothing else of the runner holds (one the application opened bare) to
/// close it.
#[derive(Default)]
pub(crate) struct RouteBook(Vec<AdoptedWindow>);

struct AdoptedWindow {
    window: Rc<dyn HostWindow>,
    routes: Weak<WindowRoutes>,
}

impl AdoptedWindow {
    fn routes_while_open(&self) -> Option<Rc<WindowRoutes>> {
        self.routes
            .upgrade()
            .filter(|routes| !routes.window_closed.get())
    }
}

impl RouteBook {
    pub(crate) fn find(&self, window: WindowId) -> Option<Rc<WindowRoutes>> {
        self.0
            .iter()
            .find(|adopted_window| adopted_window.window.id() == window)
            .and_then(|adopted_window| adopted_window.routes.upgrade())
    }

    /// Record `window`, opened with `routes`; the windows that closed since
    /// the last one leave the book, and are returned for the caller to drop
    /// outside every borrow: the last handle of a window may run its
    /// platform's teardown.
    pub(crate) fn adopt(
        &mut self,
        window: Rc<dyn HostWindow>,
        routes: Weak<WindowRoutes>,
    ) -> Vec<Rc<dyn HostWindow>> {
        let id = window.id();
        let (kept, left): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.0)
                .into_iter()
                .partition(|adopted_window| {
                    adopted_window.window.id() != id && adopted_window.routes_while_open().is_some()
                });
        self.0 = kept;
        self.0.push(AdoptedWindow { window, routes });
        left.into_iter()
            .map(|adopted_window| adopted_window.window)
            .collect()
    }

    /// Every window the runner opened that has not closed, in the order it
    /// opened.
    #[cfg_attr(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        expect(dead_code, reason = "only the desktop loop restarts its application")
    )]
    pub(crate) fn open_windows(&self) -> Vec<Rc<dyn HostWindow>> {
        self.0
            .iter()
            .filter(|adopted_window| adopted_window.routes_while_open().is_some())
            .map(|adopted_window| Rc::clone(&adopted_window.window))
            .collect()
    }
}

/// Every route and everything held, borrowed until it drops: a handler
/// method called meanwhile fails in the routing itself, before any route
/// runs, which is how a test reaches a panic of the routing's own.
#[cfg(test)]
pub(crate) struct RouteBlocker<'a> {
    _input: std::cell::RefMut<'a, Option<Route<WindowInput, DispatchEventResult>>>,
    _state_changed: std::cell::RefMut<'a, Option<Route<(), ()>>>,
    _frame_requested: std::cell::RefMut<'a, Option<Route<FrameRequest, FrameRequestOutcome>>>,
    _close_requested: std::cell::RefMut<'a, Option<Route<(), CloseDecision>>>,
    _closed: std::cell::RefMut<'a, Option<Box<dyn FnOnce()>>>,
    _surface_changed: std::cell::RefMut<'a, Option<Route<SurfaceChange, ()>>>,
    _back_requested: std::cell::RefMut<'a, Option<Route<(), ()>>>,
    _location_requested: std::cell::RefMut<'a, Option<Route<String, ()>>>,
    _back_gesture: std::cell::RefMut<'a, Option<Route<flui_platform::BackGestureEvent, ()>>>,
    _popup: std::cell::RefMut<'a, Option<Route<(PopupId, PopupEvent), ()>>>,
    _native_view: std::cell::RefMut<'a, Option<Route<(NativeViewId, NativeViewEvent), ()>>>,
    _menu_bar: std::cell::RefMut<'a, Option<Route<MenuBarEvent, ()>>>,
    _menu_entry: std::cell::RefMut<'a, Option<Route<MenuEntryId, bool>>>,
    _lift: std::cell::RefMut<'a, Option<Route<PressId, Option<OsDragRequest>>>>,
    _pending_arrivals: std::cell::RefMut<'a, PendingArrivals>,
}

#[cfg(test)]
impl WindowRoutes {
    /// Borrow every route and everything held, see [`RouteBlocker`].
    pub(crate) fn jam(&self) -> RouteBlocker<'_> {
        RouteBlocker {
            _input: self.input.0.borrow_mut(),
            _state_changed: self.state_changed.0.borrow_mut(),
            _frame_requested: self.frame_requested.0.borrow_mut(),
            _close_requested: self.close_requested.0.borrow_mut(),
            _closed: self.closed.borrow_mut(),
            _surface_changed: self.surface_changed.0.borrow_mut(),
            _back_requested: self.back_requested.0.borrow_mut(),
            _location_requested: self.location_requested.0.borrow_mut(),
            _back_gesture: self.back_gesture.0.borrow_mut(),
            _popup: self.popup.0.borrow_mut(),
            _native_view: self.native_view.0.borrow_mut(),
            _menu_bar: self.menu_bar.0.borrow_mut(),
            _menu_entry: self.menu_entry.0.borrow_mut(),
            _lift: self.lift.0.borrow_mut(),
            _pending_arrivals: self.pending_arrivals.borrow_mut(),
        }
    }
}

/// Opening a window with fresh routes, adopted, as the runner opens its
/// windows: for tests that drive a window the runner installs.
#[cfg(test)]
pub(crate) trait OpenRouted {
    /// What opening answers.
    type Opened;

    /// Open a window with `options` and fresh routes.
    fn open_routed(
        &self,
        options: flui_platform::WindowOptions,
    ) -> Result<Self::Opened, flui_native::OpenWindowError>;
}

#[cfg(test)]
impl<P: flui_native::Platform + ?Sized> OpenRouted for P {
    type Opened = Rc<dyn flui_native::HostWindow>;

    fn open_routed(
        &self,
        options: flui_platform::WindowOptions,
    ) -> Result<Self::Opened, flui_native::OpenWindowError> {
        let routes = WindowRoutes::new();
        let window = self.open_window(options, routes.clone())?;
        routes.adopt(&window);
        Ok(window)
    }
}

/// [`OpenRouted`] for the owner capability, whose open may be deferred: a
/// window that opens at once has its routes adopted.
#[cfg(test)]
pub(crate) trait OwnerOpenRouted {
    /// Open a window with `options` and fresh routes.
    fn open_routed(
        &self,
        options: flui_platform::WindowOptions,
    ) -> Result<flui_native::WindowOpen, flui_native::OpenWindowError>;
}

#[cfg(test)]
impl OwnerOpenRouted for flui_native::OwnerPlatform {
    fn open_routed(
        &self,
        options: flui_platform::WindowOptions,
    ) -> Result<flui_native::WindowOpen, flui_native::OpenWindowError> {
        let routes = WindowRoutes::new();
        let opened = self.open_window(options, routes.clone())?;
        if let flui_native::WindowOpen::Ready(window) = &opened {
            routes.adopt(window);
        }
        Ok(opened)
    }
}

#[cfg(test)]
mod tests;
