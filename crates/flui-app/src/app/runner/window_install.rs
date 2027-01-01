//! Prepare native wiring and resources before admitting joint publication.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::PlatformWindow;
use flui_runtime::owner::{InstallInitialization, PreparedInstall, WindowObservation};

use crate::app::window_registry::PreparedWindowRegistration;
#[cfg(all(
    not(target_os = "android"),
    not(target_arch = "wasm32"),
    any(test, not(target_os = "ios"))
))]
use flui_runtime::owner_turn::{CloseRequestHandler, CloseResponse, PreparedCloseRequest};

use super::InstalledHost;
use super::frame_driver::{FrameDriver, FrameInstallError, FrameRegistration, PreparedFrame};
use super::installed_host::{Installation, SplitInstall};
use super::native_bindings::PreparedNativeWindow;
use super::owner_dispatch::{PresentationDispatcher, RuntimeTask, dispatch_platform_ui_runtime};
use super::window_routes::WindowRoutes;

/// What a runner sizes a window's surface from: the
/// drawable area the window's snapshot reports, in device pixels,
/// and the scale to logical pixels.
///
/// A window that has reported no drawable area yet (it opened minimized)
/// gives its content size at scale 1; the metrics it reports once it has one
/// reach the presentation as a resize before anything is drawn there.
#[derive(Clone, Copy, Debug)]
pub(super) struct SurfaceGeometry {
    pub(super) physical: flui_foundation::geometry::Size<i32>,
    pub(super) scale: f64,
}

impl SurfaceGeometry {
    pub(super) fn of(window: &dyn PlatformWindow) -> Self {
        let state = window.state();
        if let Some(metrics) = state.metrics {
            return Self {
                physical: metrics.physical(),
                scale: metrics.scale().get(),
            };
        }
        let logical = state.content_size.get();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a window's content size in logical pixels is far below i32::MAX"
        )]
        let physical = flui_foundation::geometry::Size::new(
            logical.width.max(0.0).round() as i32,
            logical.height.max(0.0).round() as i32,
        );
        Self {
            physical,
            scale: 1.0,
        }
    }
}

pub(super) struct WindowInstall {
    host: InstalledHost,
    prepared: PreparedInstall,
    native: PreparedNativeWindow,
    initial: InstallInitialization,
    window: InstallationWindow,
}

/// Owns native closure until the complete logical/native installation succeeds.
pub(super) struct InstallationWindow {
    window: Option<Rc<dyn PlatformWindow>>,
    closed: Rc<Cell<bool>>,
    published: bool,
    /// The window's agent, vended before the install, handed to the loop's
    /// hooks once it commits.
    agent: Option<flui_view::dev_agent::AgentWindow>,
    /// The opened URLs its UI runtime took before the installation
    /// committed: committed with it, given back by any other end.
    opened: Option<super::opened::OpenedLoan>,
}

impl InstallationWindow {
    fn new(window: Rc<dyn PlatformWindow>) -> Self {
        Self {
            window: Some(window),
            closed: Rc::new(Cell::new(false)),
            published: false,
            agent: None,
            opened: None,
        }
    }

    /// Hold `loan` until the installation ends, after what it holds already.
    pub(super) fn lend(&mut self, loan: Option<super::opened::OpenedLoan>) {
        match (&mut self.opened, loan) {
            (Some(held), Some(loan)) => held.join(loan),
            (held @ None, loan) => *held = loan,
            (Some(_), None) => {}
        }
    }

    pub(super) fn native(&self) -> &Rc<dyn PlatformWindow> {
        self.window
            .as_ref()
            .expect("BUG: live installation retains its native window")
    }

    pub(super) fn cancellation(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.closed)
    }
    pub(super) fn is_closed(&self) -> bool {
        self.closed.get()
    }
    /// The installation committed: the window and the URLs opened into it
    /// are the presentation's.
    pub(super) fn publish(&mut self) {
        self.published = true;
        if let Some(loan) = self.opened.take() {
            loan.commit();
        }
    }

    pub(super) fn notify_opened(&mut self) {
        if let Some(window) = self.agent.take() {
            super::dev_agents::window_opened(window);
        }
    }
}

impl Drop for InstallationWindow {
    fn drop(&mut self) {
        // A loan ends first, as plain state: its URLs return for the owner's
        // next turn, refused when the window was closed before the commit.
        if let Some(loan) = self.opened.take() {
            if self.closed.get() {
                loan.window_closed();
            } else {
                drop(loan);
            }
        }
        let Some(window) = self.window.take() else {
            return;
        };
        let mut first = flui_foundation::panic::FirstPanic::new();
        if !self.published {
            self.closed.set(true);
            // An unpublished window's discard is contained; the first failure is kept.
            first.contain(|| {
                super::discard_window(window.as_ref(), "an unpublished installation");
            });
        }
        // A retired window's drop runs contained; the first failure is kept.
        first.contain(|| drop(window));
        {
            let agent = self.agent.take();
            // A retired window agent's drop runs contained; the first failure is kept.
            first.contain(|| drop(agent));
        }
        first.resume();
    }
}

impl WindowInstall {
    pub(super) fn new(
        host: InstalledHost,
        prepared: PreparedInstall,
        window: Rc<dyn PlatformWindow>,
    ) -> Self {
        let address = prepared.address();
        let window = InstallationWindow::new(window);
        let closing = window.cancellation();
        let dispatcher = PresentationDispatcher {
            owner_thread: std::thread::current().id(),
            address,
        };
        // Terminal closure during native preparation must survive even though
        // the logical membership is not yet visible to dispatch.
        WindowRoutes::of(&**window.native()).route_closed(move || {
            closing.set(true);
            let _ = dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::ClosePresentation(address.presentation_id),
            );
        });
        let registration = PreparedWindowRegistration::new(window.native());
        Self {
            host,
            prepared,
            native: PreparedNativeWindow {
                text_sizing: None,
                registration,
                frame: None,
                close: None,
            },
            initial: InstallInitialization {
                address,
                observations: Vec::new(),
                lifecycle: None,
            },
            window,
        }
    }

    pub(super) fn dispatcher(&self) -> PresentationDispatcher {
        PresentationDispatcher {
            owner_thread: std::thread::current().id(),
            address: self.prepared.address(),
        }
    }

    #[cfg(any(
        target_os = "android",
        target_os = "ios",
        all(test, not(target_arch = "wasm32"))
    ))]
    pub(super) fn text_sizing(
        &mut self,
        sizing: std::rc::Rc<super::native_text_sizing::NativeTextSizing>,
    ) {
        self.native.text_sizing = Some(sizing);
    }

    pub(super) fn dev_agent(&mut self, agent: Option<flui_view::dev_agent::AgentWindow>) {
        self.window.agent = agent;
    }

    /// Own the loan of the opened URLs `build_lending_ui_runtime` opened into this
    /// installation's UI runtime: committed when it commits, given back by
    /// any other end of it.
    pub(super) fn lend_opened(&mut self, loan: Option<super::opened::OpenedLoan>) {
        self.window.lend(loan);
    }

    pub(super) fn frame_driver(
        &mut self,
        driver: FrameDriver,
    ) -> Result<FrameRegistration, FrameInstallError> {
        if self.native.frame.is_some() {
            return Err(FrameInstallError::AlreadyInstalled);
        }
        let (prepared, registration) = PreparedFrame::new(self.prepared.address(), driver);
        self.native.frame = Some(prepared);
        Ok(registration)
    }

    /// Have `raster` let go of the window's swap chain before the platform
    /// takes the surface away, and make another once it gives one back
    /// ([`RasterHost::set_surface`](super::raster_host::RasterHost::set_surface)).
    ///
    /// The release is done as the platform's call returns. A surface given back
    /// repaints the window in full, which goes through the UI runtime's dispatch:
    /// that may wait for the turn that is running.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn follow_surface(&self, raster: super::raster_host::SharedRasterHost) {
        use super::owner_dispatch::RuntimeEvent;

        let dispatcher = self.dispatcher();
        let raster_of_popups = raster.clone();
        let address = dispatcher.address;
        WindowRoutes::of(&**self.window.native()).route_popup_surface(move |popup, change| {
            raster_of_popups.change_popup(address, popup, change);
        });
        WindowRoutes::of(&**self.window.native()).route_surface_changed(move |change| {
            let available = change == flui_platform::SurfaceChange::Rebuild;
            if raster.set_surface(dispatcher.address, available) {
                // A refused delivery means the presentation is gone.
                let _ = dispatch_platform_ui_runtime(
                    dispatcher,
                    RuntimeTask::Event(RuntimeEvent::SurfaceRestored),
                );
            }
        });
    }

    #[cfg(all(
        not(target_os = "android"),
        not(target_arch = "wasm32"),
        any(test, not(target_os = "ios"))
    ))]
    pub(super) fn close_requests(&mut self, handler: Option<CloseRequestHandler>) {
        let address = self.prepared.address();
        let mut close = PreparedCloseRequest::new(address, self.window.native(), handler);
        if let Some(guard) = self.prepared.close_guard() {
            close = close.guard(guard);
        }
        self.native.close = Some(close);
        let router = self.host.native().close_requests();
        let closing = Rc::downgrade(self.window.native());
        WindowRoutes::of(&**self.window.native()).route_close_requested(
            // An answer other than `Close` keeps the window open: closing on
            // an answer this host does not know could discard unsaved work.
            move || {
                if router.consult(address, flui_view::CloseReason::User) == CloseResponse::Close {
                    flui_platform::CloseDecision::Close
                } else {
                    flui_platform::CloseDecision::KeepOpen
                }
            },
            move || {
                if let Some(window) = closing.upgrade() {
                    super::close_granted_request(&*window);
                }
            },
        );
    }

    #[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
    pub(super) fn on_close(&self, run: impl FnOnce() + 'static) {
        let closed = self.window.cancellation();
        WindowRoutes::of(&**self.window.native()).route_closed(move || {
            closed.set(true);
            run();
        });
    }

    pub(super) fn observe(&mut self, observation: WindowObservation) {
        self.initial.observations.push(observation);
    }

    /// Follow the window's snapshot into its presentation: the one
    /// subscription a window has for its facts (ADR-0254 §1).
    ///
    /// Each `state_changed` reads the snapshot and compares it with the one
    /// seen before (`RuntimeEvent::of_state_change`): the metrics, safe
    /// area, appearance, execution state, focus, whether the content is seen
    /// and the hover reach the presentation as the facts that changed, and
    /// the `WindowHandle` subscribers get the new state. A change of display,
    /// or of the scale its display gives the window, wakes the owner, whose
    /// next turn samples the platform's display snapshot and re-derives every
    /// window's display and refresh period (ADR-0236).
    ///
    /// The subscription is registered before the seed is read, so a change
    /// between the two is compared against the seed rather than lost, and the
    /// presentation starts with the window's real facts, display and period
    /// before its first frame.
    pub(super) fn observe_window(&mut self) {
        use super::owner_dispatch::RuntimeEvent;

        let window = Rc::clone(self.window.native());
        let dispatcher = self.dispatcher();
        let location_dispatcher = self.dispatcher();
        let gesture_dispatcher = self.dispatcher();
        WindowRoutes::of(&*window).route_back_requested(move || {
            let _ = dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Event(RuntimeEvent::SystemBack),
            );
        });
        WindowRoutes::of(&*window).route_location_requested(move |location| {
            let _ = dispatch_platform_ui_runtime(
                location_dispatcher,
                RuntimeTask::Event(RuntimeEvent::SystemLocation(location)),
            );
        });
        WindowRoutes::of(&*window).route_back_gesture(move |event| {
            let _ = dispatch_platform_ui_runtime(
                gesture_dispatcher,
                RuntimeTask::Event(RuntimeEvent::BackGesture(event)),
            );
        });
        WindowRoutes::of(&*window).route_popup(move |id, event| {
            // A refused delivery means the presentation is gone, and its
            // popups with it.
            let _ = dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Event(RuntimeEvent::Popup(id, event)),
            );
        });
        WindowRoutes::of(&*window).route_native_view(move |id, event| {
            let _ = dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Event(RuntimeEvent::NativeView(id, event)),
            );
        });
        WindowRoutes::of(&*window).route_menu_bar(
            move |event| {
                let _ = dispatch_platform_ui_runtime(
                    dispatcher,
                    RuntimeTask::Event(RuntimeEvent::MenuBar(event)),
                );
            },
            move |id| super::owner_dispatch::is_menu_entry_enabled(dispatcher, id),
        );
        WindowRoutes::of(&*window)
            .route_lift(move |press| super::owner_dispatch::lift(dispatcher, press));
        // Bound to this host's owner now, so a late change after a replacement
        // wakes the retired owner only (a cheap defence; nothing pins it).
        let proxy = super::host::with_owner_platform(flui_native::OwnerPlatform::proxy);
        let seen = Rc::new(RefCell::new(None::<flui_platform::WindowState>));
        // Weak: the route lives in the window's own handler, and a strong
        // capture would keep the window alive past close.
        let observed = Rc::downgrade(&window);
        let last = Rc::clone(&seen);
        WindowRoutes::of(&*window).route_state_changed(move || {
            let Some(window) = observed.upgrade() else {
                return;
            };
            // Read with no lock held: the window is platform code.
            let next = window.state();
            // The baseline moves before delivery: a change a subscriber makes
            // re-enters here and is compared against this snapshot. Every
            // event is then delivered, a panicking one included.
            let followed = RuntimeEvent::follow(&mut last.borrow_mut(), next);
            if followed.display_moved
                && let Some(proxy) = &proxy
            {
                // A failed wake leaves the owner's retry debt; nothing to do.
                let _ = proxy.wake();
            }
            RuntimeEvent::deliver_each(followed.events, |event| {
                // A refused delivery means the presentation is gone.
                let _ = dispatch_platform_ui_runtime(dispatcher, RuntimeTask::Event(event));
            });
        });
        let seed = window.state();
        *seen.borrow_mut() = Some(seed.clone());
        if !seed.is_seen() {
            super::owner_dispatch::sync_window_slot_visibility(self.prepared.address(), false);
        }
        self.observe(WindowObservation::Snapshot {
            execution: seed.execution,
            focused: seed.focus.is_focused(),
            visible: seed.is_seen(),
        });
        if let Some(metrics) = seed.metrics {
            self.observe(WindowObservation::Metrics(metrics));
        }
        self.observe(WindowObservation::Insets(seed.insets));
        self.observe(WindowObservation::Brightness(seed.brightness));
        self.host.displays().follow(dispatcher, &window);
        let display = self.host.displays().derive(window.as_ref());
        self.observe(WindowObservation::Display(display));
    }

    /// Complete Web bootstrap wiring before sampling and publishing native state.
    #[cfg(any(
        target_arch = "wasm32",
        all(test, not(target_os = "android"), not(target_os = "ios"))
    ))]
    pub(super) fn submit_web(mut self, driver: FrameDriver) -> anyhow::Result<()> {
        use super::owner_dispatch::{
            dispatch_platform_frame, install_input_wiring, with_owner_callback,
        };

        let window = Rc::clone(self.window.native());
        let dispatcher = self.dispatcher();
        install_input_wiring(dispatcher, window.as_ref());
        let binding = self.frame_driver(driver)?.binding;
        WindowRoutes::of(&*window).route_frame_requested(move |request| {
            with_owner_callback(|_| dispatch_platform_frame(dispatcher, binding, request))
        });
        self.terminal_callbacks();
        // The subscription precedes the seed. Keep redraw ownership published
        // before lifecycle reconciliation can synchronously request a frame.
        self.observe_window();
        let displaced =
            super::host::APP_RUNTIME.with(|slot| slot.borrow().register_redraw_window(window));
        drop(displaced);
        self.submit()
            .outcome()
            .expect("BUG: the fresh web host completes its initial installation synchronously")?;
        Ok(())
    }

    #[cfg(all(not(target_os = "ios"), not(target_arch = "wasm32")))]
    pub(super) fn lifecycle(&mut self, lifecycle: flui_scheduler::AppLifecycleState) {
        self.initial.lifecycle = Some(lifecycle);
    }

    /// Close the window when the platform quits, unless something closed it
    /// first.
    ///
    /// The flag is set by the window's native close (the `closed` route that
    /// [`new`](Self::new) registers) and by a cancelled installation, and each
    /// owns the presentation's retirement. Android's `Destroy` fires that close
    /// before its loop exits and runs this hook, and the close retires the sole
    /// presentation together with its UI runtime, so a second close here would
    /// only be refused by a runtime that no longer exists.
    #[cfg(any(test, target_os = "android", target_arch = "wasm32"))]
    pub(super) fn terminal_callbacks(&self) {
        let closed = self.window.cancellation();
        let dispatcher = self.dispatcher();
        super::host::route_quit(move || {
            if !closed.replace(true) {
                super::owner_dispatch::close_this_window(dispatcher);
            }
        });
    }

    pub(super) fn submit(self) -> Installation {
        let host = self.host.clone();
        host.submit(self.split())
    }

    /// The halves that wait in the owner's queue, and what answers for them. The window is listed
    /// as being installed from here on.
    pub(super) fn split(self) -> SplitInstall {
        SplitInstall::new(
            &self.host,
            self.prepared,
            self.native,
            self.initial,
            self.window,
        )
    }
}
