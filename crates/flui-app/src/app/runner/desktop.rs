use crate::app::hot_reload::{CodeReload, RuntimeReload, ScenePlugin};
use flui_foundation::panic::{FirstPanic, catch};
use flui_native::HostWindow;
use flui_platform::PlatformWindow;
use flui_scheduler::AppLifecycleState;
use std::rc::Rc;
use std::sync::Arc;

use super::first_reveal::FirstReveal;
use super::frame_pacing::{
    AfterPump, FallbackWake, PendingWork, WakeAction, after_pump, frame_is_dirty,
    keeps_frame_gate_open, wake_action,
};
use super::host::{APP_RUNTIME, desktop_secondary_wake_deadline, merge_wake_deadlines};
use super::owner_dispatch::{
    PresentationDispatcher, close_this_window, dispatch_platform_frame, install_input_wiring,
    prepare_ui_runtime_alongside,
};
use super::placement::RememberedPlacement;
use super::raster_host::{RasterSlot, ThreadSettled};
use super::window_routes::WindowRoutes;
use crate::app::AppConfig;

pub(super) struct RenderedMain {
    pub(super) window: Rc<dyn HostWindow>,
    pub(super) address: flui_foundation::PresentationAddress,
    pub(super) installation: super::installed_host::Installation,
}

/// What a window this module's runner renders into carries from its open to
/// its installation: the handler it is opened with, and the placement it
/// opens from when it remembers one.
///
/// The main window and a content-bearing secondary window are opened with
/// one; [`install_desktop_window`] takes it.
pub(super) struct OpeningWindow {
    routes: Rc<WindowRoutes>,
    remembered: Option<RememberedPlacement>,
}

impl OpeningWindow {
    /// What the window `config` describes carries: fresh routes, and the
    /// read of its remembered placement, started here, before the window
    /// opens, so its first reveal can already be in place. The caller opens
    /// the window once [`recall_settled`](Self::recall_settled) says so.
    pub(super) fn new(config: &AppConfig) -> Self {
        Self {
            routes: WindowRoutes::new(),
            remembered: RememberedPlacement::recall(config),
        }
    }

    /// What a window that is already open carries into the installation of
    /// a new application (ADR-0393 §4): the routes it was opened with, which
    /// the native window keeps calling, and its placement, recorded from now
    /// on under `config`'s name. The window does not move: what its read
    /// finds is not restored.
    pub(super) fn kept(routes: Rc<WindowRoutes>, config: &AppConfig) -> Self {
        Self {
            routes,
            remembered: RememberedPlacement::recall(config),
        }
    }

    /// Whether the window may open now: it remembers no placement, or the
    /// read of it answered or reached its bound
    /// ([`RECALL_BOUND`](crate::app::placement_recorder::RECALL_BOUND)).
    pub(super) fn recall_settled(&mut self) -> bool {
        self.remembered
            .as_mut()
            .is_none_or(RememberedPlacement::poll)
    }

    /// When the window stops waiting for its placement read; `None` when it
    /// does not wait.
    pub(super) fn recall_deadline(&self) -> Option<std::time::Instant> {
        self.remembered
            .as_ref()
            .and_then(RememberedPlacement::deadline)
    }

    /// Open the window on `owner`: [`AppConfig::window_options`] among the
    /// owner's displays, where the
    /// window was last time when it remembers a placement and the read found
    /// one in time, with the reveal deferred to the first presented frame.
    ///
    /// The deferral is a promise to call
    /// `PlatformWindow::reveal_after_first_frame`, and
    /// [`install_desktop_window`] is what keeps it (the [`FirstReveal`]
    /// policy wired into its frame closure), and every window the runner
    /// opens is one it installs.
    pub(super) fn open(
        &self,
        config: &AppConfig,
        owner: &flui_native::OwnerPlatform,
    ) -> Result<flui_native::WindowOpen, flui_native::OpenWindowError> {
        let mut options = config
            .window_options(owner.display_snapshot().ok().as_ref())
            .reveal(flui_platform::WindowReveal::AfterFirstFrame);
        if let Some(remembered) = &self.remembered {
            remembered.restore_into(&mut options, owner);
        }
        owner.open_window(options, self.routes.clone())
    }

    /// The native window exists: the routes it was opened with are found by
    /// its id from now on.
    pub(super) fn adopt(&self, window: &Rc<dyn HostWindow>) {
        self.routes.adopt(window);
    }

    /// Record the placement of the window, presented at `address`, from now
    /// on, when it remembers one.
    fn keep_placement(
        self,
        address: flui_foundation::PresentationAddress,
    ) -> Option<super::placement::PlacementClose> {
        self.remembered?.keep(address)
    }
}

/// Which window an installation makes.
pub(super) enum InstalledWindow {
    /// The run's main window, whose runtime takes the opened URL for the
    /// application.
    Main,
    /// A window opened through `Windows`, with the first frame its open is
    /// answered at, which reads the panics its tree recovers from until then.
    Opened(Rc<super::window_host::FirstMount>),
}

/// Mounts the application's root in the runtime of its window, wrapped as
/// [`app_root`](flui_widgets::app_root) does.
pub(super) type AttachRoot<'a> =
    &'a dyn Fn(&crate::app::ui_runtime::UiRuntime) -> Result<(), flui_view::__runtime::AttachError>;

/// Install a tree in `host_window`, the window `opening` opened, as the
/// `installed` window. `attach_root` mounts the tree in the runtime of the window; the installation
/// does not name the type of the root, so that it is compiled once and not for each application.
pub(super) fn install_desktop_window(
    attach_root: AttachRoot<'_>,
    config: &AppConfig,
    code_reload: CodeReload,
    host_window: Rc<dyn HostWindow>,
    host_lifecycle: AppLifecycleState,
    opening: OpeningWindow,
    installed: InstalledWindow,
) -> Result<RenderedMain, crate::app::AppWindowError> {
    let presentation_window =
        super::configured_presentation_window(Rc::clone(&host_window), config);
    let (is_main_window, first_mount) = match installed {
        InstalledWindow::Main => (true, None),
        InstalledWindow::Opened(first_mount) => (false, Some(first_mount)),
    };
    let window = Rc::clone(presentation_window.window());
    let mut rollback = std::mem::DropGuard::new(
        (Rc::clone(&window), None::<PresentationDispatcher>),
        |(window, dispatcher)| {
            let released =
                APP_RUNTIME.with(|slot| slot.borrow().release_redraw_window_for(window.id()));
            crate::app::application_control::contain(|| drop(released));
            if let Some(dispatcher) = dispatcher {
                crate::app::application_control::contain(|| close_this_window(dispatcher));
            }
            crate::app::application_control::contain(|| {
                super::discard_window(window.as_ref(), "a rolled-back main window");
            });
        },
    );
    // The reveal deadline belongs to this presentation. The native frame
    // registry retains its metadata even while its driver is leased.

    // 0d. The window's deferred first reveal (see `FirstReveal`): the
    // platform opened it hidden-but-intended-visible, and the frame closure
    // below hands it the reveal on the first presented frame, or at the
    // policy's fallback bound. Its deadline joins the wake hook and the
    // dirty predicate like every other wake-deadline source here.
    let first_reveal = Rc::new(FirstReveal::new());

    let geometry = super::window_install::SurfaceGeometry::of(window.as_ref());
    let phys_size = geometry.physical;

    // 3. Mount root widget at the LOGICAL size; the framework lays out
    // in logical pixels and the paint root's DPR transform maps to the
    // physical surface. `UiRuntime::try_new` applies the DPR to the freshly
    // built pipeline before returning, so the RenderView configuration
    // and the first frame agree on the scale from construction.
    let scale_factor = geometry.scale;
    // The opened URLs its runtime took are on loan until the installation
    // commits; a return before it is prepared gives them back.
    let (ui_runtime, opened) = match super::host::build_lending_ui_runtime(
        presentation_window,
        scale_factor,
        is_main_window,
    ) {
        Ok(built) => built,
        Err(e) => {
            tracing::error!(error = %e, "UiRuntime construction failed");
            return Err(crate::app::AppWindowError::Mount {
                source: Arc::new(e),
            });
        }
    };

    // Debug overlay: `Some` stats IS the enable flag, so this is the
    // single point that turns the frame path's overlay work on.
    ui_runtime.set_performance_overlay(config.show_performance_overlay);
    ui_runtime.set_debug_overlays(config.debug_overlays);
    ui_runtime.set_motion_override(config.motion_override);

    // Typed frame-failure route: failures are contained
    // per presentation either way; this only adds the embedder's
    // delivery.
    match &first_mount {
        Some(mount) => {
            let mount = Rc::clone(mount);
            config.install_frame_failure_handler_beside(&ui_runtime, move |report| {
                mount.witness(report);
            });
        }
        None => config.install_frame_failure_handler(&ui_runtime),
    }
    ui_runtime.set_frame_failure_detail(config.frame_failure_detail);
    config.install_input_tap(&ui_runtime);
    config.install_dev_tree_observer(&ui_runtime);
    config.install_error_view_builder(&ui_runtime);

    ui_runtime.enter(|ui_runtime| ui_runtime.update_host_lifecycle(host_lifecycle));
    let attach = ui_runtime.enter(|ui_runtime| attach_root(ui_runtime));
    if let Err(e) = attach {
        tracing::error!("Root widget attach failed: {:?}", e);
        return Err(crate::app::AppWindowError::Mount {
            source: Arc::new(e),
        });
    }
    let code_reload = code_reload.register_ui_runtime(&ui_runtime);
    // The application's request to rebuild a given-up GPU device
    // (`AppHandle::retry_render_device`, ADR-0267) asks this window for a
    // frame, which acts on it.
    let device_retry = APP_RUNTIME.with(|slot| {
        slot.borrow()
            .application
            .main_ingress
            .as_ref()
            .map(|ingress| ingress.device_retry().watch(&ui_runtime.wake_handle()))
    });
    // The development agent's window is vended while the ui_runtime is still
    // ours: if the installation below fails, the ui_runtime drops it, and the
    // hooks are handed only a window that finished installing, whatever
    // configuration the application opened it with.
    let agent_window = super::dev_agents::vend(&ui_runtime, ui_runtime.presentation_id());

    // 3c. Construct the per-window owner and its bounded command inbox.
    // The wake is the existing chain: `wake_frame` sets `needs_redraw` and
    // asks the window for a frame, so a command sent to an idle loop produces
    // the frame whose drain observes it.
    tracing::info!(
        { flui_foundation::diagnostics::PRESENTATION_ID } = ui_runtime.presentation_id().as_u64(),
        inbox_capacity = ui_runtime.command_sender().capacity(),
        "UiRuntime constructed"
    );
    let textures = ui_runtime.texture_registry(ui_runtime.presentation_id());
    let mut installation = prepare_ui_runtime_alongside(ui_runtime, Rc::clone(&window));
    installation.lend_opened(opened);
    let owner_dispatch = installation.dispatcher();
    rollback.1 = Some(owner_dispatch);

    // 3c1. Wire this presentation into the close-request seam: the
    // application's own answer to "may this window close?", plus the entry
    // that makes the window closable programmatically afterwards.
    installation.close_requests(config.close_request_handler.clone());

    // 3c2. The frame-pacing fallback (ADR-0353): a non-blocking bound on
    // ticker-driven wakes that present nothing, anchored to this
    // window's own display period. Replaces the fixed 16 ms
    // `thread::sleep` on this very thread — which was the only pacer on
    // any stack whose present does not block at vsync, and which
    // quantized every animation to ~60 Hz and blocked input for its
    // duration. It keeps no period of its own: every arm reads the
    // presentation's current refresh interval, which follows the display the
    // window is on (a mode switch, a move to another monitor, a display that
    // reports nothing) with or without a resize.
    let fallback = Rc::new(FallbackWake::new());

    // 3d. The window's wall-clock wake sources: the owner loop consults them
    // every idle iteration instead of blocking forever, so the pacing
    // fallback and the first reveal still wake the loop while nothing else
    // is dirty (the raster work of the window is the loop's own term, in
    // `AppRuntime::next_wake`). Read only while this presentation's frames
    // are enabled.
    let deadlines = Rc::new(DesktopWakeDeadlines {
        fallback: Rc::clone(&fallback),
        first_reveal: Rc::clone(&first_reveal),
    });

    // 4. The window's slot on the loop's raster executor (ADR-0305): the
    // first window to attach places the executor on its surface, which
    // picks the adapter; every later window is a slot on the same device.
    // The slot holds the window's surface target, which the raster side may
    // hold on any thread, never the window itself (ADR-0254 §5). It is
    // unconfigured until its first frame measures the window.
    let host = APP_RUNTIME.with(|slot| slot.borrow().raster_host.clone());
    let display = super::host::display_color_of(window.as_ref());
    let attached = host
        .try_with(|host| {
            host.attach(
                window.as_ref(),
                owner_dispatch.address,
                config,
                textures,
                display,
            )
        })
        // A window opened from code the host's turn runs (a scene's `Drop`,
        // a tracing subscriber) finds it busy: refused, as a GPU that gives
        // no surface is.
        .unwrap_or_else(|| Err(super::raster_host::host_busy()));
    if let Err(error) = attached {
        tracing::error!(%error, "GPU init failed");
        return Err(crate::app::AppWindowError::Renderer {
            source: Arc::new(error),
        });
    }
    let raster = RasterSlot {
        host,
        address: owner_dispatch.address,
        size: (phys_size.width as u32, phys_size.height as u32),
        device: flui_engine::device::DeviceHealth::Healthy,
        renderer_dead: false,
    };
    let surface_host = raster.host.clone();

    // 5. Register input callback -> entered ui_runtime input dispatch
    install_input_wiring(owner_dispatch, window.as_ref());

    // Install frame resources once; native deliveries carry only their binding.
    installation.dev_agent(agent_window);
    let frame = installation
        .frame_driver(super::frame_driver::FrameDriver::Desktop(
            DesktopFrameDriver {
                raster,
                scene_plugin: code_reload.scene_plugin(),
                code_reload,
                deadlines,
                reveal_window: Rc::downgrade(&window),
                uncovered: super::uncovered_color::UncoveredColor::of(&host_window),
                device_retry,
                first_mount,
            },
        ))
        .map_err(|error| crate::app::AppWindowError::Mount {
            source: Arc::new(error),
        })?;
    let binding = frame.binding;
    super::window_routes::WindowRoutes::of(&*window).route_frame_requested(move |request| {
        dispatch_platform_frame(owner_dispatch, binding, request)
    });

    // A window that hides may lose its surface with it (Wayland): the slot
    // lets go of its swap chain before this returns, and makes another as the
    // window is shown (`RasterHost::set_surface`), as on the phones.
    installation.follow_surface(surface_host);

    // 8. Lifecycle callbacks
    //
    // Detached is dispatched through the ui_runtime because shutdown must
    // cancel any pointer sequence whose platform Up/Cancel will never
    // arrive before lifecycle observers run.

    // Explicit quit also reaches ui_runtimes whose windows never closed. The
    // loop-owned callback visits surviving ui_runtimes rather than capturing
    // this primary dispatch address, which may already be uninstalled.

    // Window close -> close THIS window's own presentation before the
    // platform decides whether to exit. Load-bearing ordering, not just
    // bookkeeping hygiene: a native host's close handling
    // delivers a window's `closed` (this route) BEFORE it consults the
    // exit-policy hook `install_exit_policy_hook` installs above
    // (`AppRuntime::should_exit`, which decides purely from
    // `AppRuntime`'s own ui_runtime registry, never this backend's native
    // window count). Without this call, closing this app's only window
    // would leave the ui_runtime registry non-empty forever — nothing else
    // ever removes it — and the exit-policy hook would report "don't
    // exit" on every subsequent window close, including the very last
    // one, silently hanging the app open with no window left at all.
    // `close_this_window` (not `request_ui_runtime_uninstall` directly) closes
    // this presentation, which reduces to the full uninstall of its
    // ui_runtime because every runner window is its ui_runtime's sole
    // presentation.
    // The tail `teardown_platform_ui_runtime()` call still runs once
    // `Platform::run` actually returns, for the clipboard/redraw-window
    // cleanup no per-window close performs.
    let closing_window_id = window.id();
    let placement = opening.keep_placement(owner_dispatch.address);
    installation.on_close(move || {
        tracing::info!("Window closed");
        if let Some(placement) = &placement {
            let _: super::placement::Closing = placement.finish();
        }
        super::main_window::main_window_closing(owner_dispatch.address);
        let closed = catch(|| {
            close_this_window(owner_dispatch);
        });
        // Release the redraw-poke slot's pin on this window NOW, while
        // the platform event loop is still alive — this slot was the
        // one `Arc` that survived `Platform::run`, deferring the
        // window's native teardown (and, before the platform's own
        // callback clear existed, the GPU surface teardown chained
        // behind it) to after the loop was gone: the Wayland post-quit
        // SIGSEGV. Keyed by id, not unconditional, so
        // closing another window never unpins this one.
        // Dropped outside the TLS borrow: the native window's own drop
        // may re-enter platform code.
        let released =
            APP_RUNTIME.with(|slot| slot.borrow().release_redraw_window_for(closing_window_id));
        drop(released);
        super::main_window::main_window_closed(owner_dispatch.address);
        if let Err(payload) = closed {
            payload.raise();
        }
    });

    // No `WindowHandler::close_requested` registration here: step 3c1 above installed
    // it, together with the router entry it consults, so the two can
    // never be wired apart.

    // 7. The window's facts — metrics, focus, visibility, execution, hover,
    // appearance, safe area and display — reach the presentation from its
    // one snapshot subscription, seeded from the snapshot read right after
    // it; the resize applier installed above (not the subscription) touches
    // the renderer.
    installation.observe_window();

    // 9. Store the window in AppRuntime's redraw-poke slot — BEFORE
    // marking the lifecycle Resumed or requesting the initial redraw.
    // Both of those can synchronously run the first frame through
    // `dispatch_platform_ui_runtime`; if the slot were still empty at that
    // point, anything resolving it during that frame would silently
    // no-op instead of waking the loop.
    let displaced =
        APP_RUNTIME.with(|slot| slot.borrow().register_redraw_window(Rc::clone(&window)));
    drop(displaced);

    // Start the host through the shared lifecycle dispatch. Each
    // presentation derives its initial state from observed native facts,
    // so a hidden or unfocused window starts Hidden or Inactive even
    // though the host itself is running.
    debug_assert_eq!(
        std::thread::current().id(),
        owner_dispatch.owner_thread,
        "desktop bootstrap must run on the ui_runtime's owner thread"
    );
    installation.lifecycle(host_lifecycle);

    // Publication applies the initial observations before waking or announcing
    // the window. Reentrant callers retain the pending completion receipt.
    let installation = installation.submit();
    let _ = std::mem::DropGuard::dismiss(rollback);
    Ok(RenderedMain {
        window: host_window,
        address: owner_dispatch.address,
        installation,
    })
}

pub(super) struct DesktopFrameDriver {
    pub(super) deadlines: Rc<DesktopWakeDeadlines>,
    pub(super) raster: RasterSlot,
    pub(super) code_reload: RuntimeReload,
    /// The loop's scene hook, which may draw this window's frame in
    /// place of the widget tree (ADR-0391).
    pub(super) scene_plugin: ScenePlugin,
    pub(super) reveal_window: std::rc::Weak<dyn PlatformWindow>,
    pub(super) uncovered: super::uncovered_color::UncoveredColor,
    pub(super) device_retry: Option<crate::app::application_control::DeviceRetryWatch>,
    /// The first frame of a window opened through `Windows`, which answers
    /// its open; taken by the first frame whose pump ran or that the scene
    /// plugin drew (`first_frame_ran`).
    pub(super) first_mount: Option<Rc<super::window_host::FirstMount>>,
}

/// The UI runtime a window's frame ran in and the window's presentation in
/// it: what a present that did not wait for the refresh reads to pace the
/// window's next frame (`DesktopFrameDriver::pace_unblocked_present`).
pub(super) type WindowRuntime<'a> = (
    &'a crate::app::ui_runtime::UiRuntime,
    flui_foundation::PresentationId,
);

/// Presentation-owned pacing sources, retained even while its driver is leased.
pub(super) struct DesktopWakeDeadlines {
    pub(super) fallback: Rc<FallbackWake>,
    pub(super) first_reveal: Rc<FirstReveal>,
}

impl DesktopWakeDeadlines {
    /// Defer the next ticker-only wake of `presentation` after a pump that
    /// presented nothing, to a fraction of the refresh interval it is paced by
    /// right now: read from the presentation here, at the arm, so a display
    /// that changed mode, or a window that moved to another display, is
    /// followed without waiting for a resize. Returns the armed instant.
    pub(super) fn defer_after_no_present(
        &self,
        ui_runtime: &crate::app::ui_runtime::UiRuntime,
        presentation: flui_foundation::PresentationId,
        now: web_time::Instant,
    ) -> web_time::Instant {
        self.fallback.arm_after_no_present(
            now,
            ui_runtime.frame_interval(presentation),
            ui_runtime.has_pending_tree_work(),
        )
    }

    /// After a pump that presented nothing and left nothing pending: a
    /// pending fallback no longer holds tree work
    /// ([`FallbackWake::release_held_work`]).
    pub(super) fn settle_after_no_present(&self) {
        self.fallback.release_held_work();
    }

    /// The earliest armed deadline: the pacing fallback and the first
    /// reveal; the loop counts the raster work of each window whose frames
    /// run itself (`RasterHost::wake_deadline`). `period` is the
    /// presentation's current refresh interval, which the pacing fallback
    /// needs to tell a late wake from one that is never coming.
    pub(super) fn next_wake(
        &self,
        frames_enabled: bool,
        period: std::time::Duration,
    ) -> Option<web_time::Instant> {
        if !frames_enabled {
            return None;
        }
        let deadline = merge_wake_deadlines(
            self.fallback
                .next_wake(crate::app::runner::run_now(), period),
            self.first_reveal.next_deadline(),
        );
        desktop_secondary_wake_deadline(deadline, frames_enabled)
    }
}

impl DesktopFrameDriver {
    pub(super) fn installed() {
        super::host::with_owner_platform(|owner| owner.activate(false));
        tracing::info!("Desktop platform initialized with callbacks");
    }

    /// The platform's new size, which layout reads and the next frame
    /// configures the slot for.
    pub(super) fn resize(&mut self, metrics: flui_foundation::geometry::WindowMetrics) {
        let physical = metrics.physical();
        self.raster.size = (
            physical.width.unsigned_abs(),
            physical.height.unsigned_abs(),
        );
    }

    /// Show the window its first frame was deferred for.
    fn reveal(&self) {
        if let Some(window) = self.reveal_window.upgrade() {
            window.reveal_after_first_frame();
            // What the run registers with Windows waits for its first frame
            // shown, so it never competes with the start.
            #[cfg(windows)]
            super::associations::start_pending();
        }
    }

    /// A frame of the window presented at `at`, in its wake or settled after
    /// the wake that submitted it: the pacing fallback stands down, a present
    /// that did not wait for the refresh paces the next frame
    /// ([`Self::pace_unblocked_present`], given the window's runtime), and the
    /// first reveals the window. Both pacing steps come before the reveal
    /// runs platform code, so a panic there leaves the window paced.
    pub(super) fn after_presented(&self, at: web_time::Instant, paced: Option<WindowRuntime<'_>>) {
        self.deadlines.fallback.record_present(at);
        if let Some((ui_runtime, presentation)) = paced {
            self.pace_unblocked_present(ui_runtime, presentation, at);
        }
        if self.deadlines.first_reveal.after_frame(true, at) {
            self.reveal();
        }
    }

    /// A frame of the window presented at `at` in a mode whose present does
    /// not wait for the refresh (`Mailbox`, `Immediate` on a surface the
    /// display paces, ADR-0462 §2): nothing held the loop to the display's
    /// cadence, so a next frame the window still wants (its gate stays open)
    /// waits for the deadline a frame that presented nothing arms, anchored to
    /// this present. A window that wants no frame arms nothing, so a still
    /// window runs no pump at that deadline, and any other present paces
    /// itself.
    fn pace_unblocked_present(
        &self,
        ui_runtime: &crate::app::ui_runtime::UiRuntime,
        presentation: flui_foundation::PresentationId,
        at: web_time::Instant,
    ) {
        let wants_frame = keeps_frame_gate_open(
            ui_runtime.needs_redraw(),
            ui_runtime.scheduler().is_frame_scheduled(),
            ui_runtime.has_pending_work(),
        );
        if wants_frame && self.raster.paces_by_refresh() {
            let _deadline = self
                .deadlines
                .defer_after_no_present(ui_runtime, presentation, at);
        }
    }

    pub(super) fn wake(
        &mut self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
        presentation: flui_foundation::PresentationId,
    ) {
        // What a raster thread finished since the last wake settles first,
        // whatever this wake goes on to do: a settled frame frees its place,
        // which the gate below reads, and its failure arms the runtime's
        // retry (ADR-0305 §4). What the frames became paces the window and
        // counts toward its first reveal as a frame of this wake does. A
        // panic of the code the settlements ran is this window's: the rest
        // of the wake runs, then it resumes here.
        let (settled, mut caught) = self.raster.settle(ui_runtime);
        // The reveal runs platform code: contained on its own, so a panic
        // there neither drops the settlements' first one nor skips the
        // wake's frame.
        let settled_at = crate::app::runner::run_now();
        let runtime: &crate::app::ui_runtime::UiRuntime = ui_runtime;
        let _paced =
            caught.contain(|| self.after_settled(settled, settled_at, (runtime, presentation)));
        let deferred = caught.contain(|| self.turn(ui_runtime, presentation));
        // The outcome of a reassemble this turn ran names what its frame left behind (ADR-0394
        // §2): a turn whose gate deferred the frame leaves it for the turn that draws, and one
        // that panicked reports it now.
        if deferred != Some(true) {
            let code_reload = &self.code_reload;
            let _reported = caught
                .contain(|| ui_runtime.enter(|ui_runtime| code_reload.report_owed(ui_runtime)));
        }
        // A wake that leaves no frame on a raster thread (none ran, none
        // presented, or the thread settled the last one) tells the host, which
        // may hold the next frame for the one it delivered (Wayland's
        // configure). The host's code is contained like the reveal's.
        let raster = &self.raster;
        let _told = caught.contain(|| raster.notify_if_settled());
        caught.resume();
    }

    /// Pace the window on what its frames a raster thread finished became,
    /// as on a frame of the wake itself.
    fn after_settled(
        &self,
        settled: ThreadSettled,
        at: web_time::Instant,
        window: WindowRuntime<'_>,
    ) {
        match settled {
            ThreadSettled::Nothing => {}
            ThreadSettled::Presented => self.after_presented(at, Some(window)),
            ThreadSettled::NotPresented => {
                if self.deadlines.first_reveal.after_frame(false, at) {
                    self.reveal();
                }
            }
        }
    }

    /// The wake past its settlements: the gate, then the frame and its
    /// pacing. Answers whether the widget tree's frame is still to come: the gate deferred it
    /// though the window draws.
    fn turn(
        &mut self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
        presentation: flui_foundation::PresentationId,
    ) -> bool {
        // The application's request to rebuild a given-up device: it takes
        // the device out of the runtime's abandoned state, which the frame's
        // slot reads as the request (`RasterSlot::pump`).
        let retry_requested = self
            .device_retry
            .as_mut()
            .is_some_and(crate::app::application_control::DeviceRetryWatch::take_request);
        let code_reload_frame = &self.code_reload;
        let scene_plugin = &self.scene_plugin;
        let raster = &self.raster;
        let fallback = &self.deadlines.fallback;
        let first_reveal = &self.deadlines.first_reveal;
        // The gate half of the wake runs inside one ui_runtime entry and
        // decides; the pump below enters the ui_runtime itself.
        let raster_deadline = self.raster.frame_deadline();
        let (action, now, display_color, plugin_frame, seen) = ui_runtime.enter(|ui_runtime| {
            code_reload_frame.poll_and_apply(ui_runtime);

            let scheduler = ui_runtime.scheduler();

            // A wake of a runtime that runs frames is a platform-delivered
            // frame request (`docs/adr/ADR-0044-driver-loop-hybrid.md`), and
            // any other the owner's own turn (`serve_unseen_runtimes`), which
            // says nothing of a display. Recorded before the gate below decides
            // whether anything runs: pacing feedback observes the platform's
            // delivery timing. `now` is read once and is also the pump's frame
            // timestamp, so the sample and the frame agree.
            let now = crate::app::runner::run_now();
            if ui_runtime.runs_frames() {
                ui_runtime.record_compositor_tick(now);
            }

            // Owner-inbox drain at the frame boundary, before the dirty gate,
            // so a command-driven redraw is observed by the frame its wake
            // produced. Drained closures never run under the slot's borrow.
            let inbox_redraw = ui_runtime.drain_owner_inbox();
            // A requested rebuild takes a given-up device out of its held
            // state, which asks for the frame the executor rebuilds it in.
            if retry_requested {
                ui_runtime.retry_render_device();
            }

            // A live scene plugin owns this window's frame
            // (`ScenePlugin::own_frame`, the rule every native runner
            // follows, ADR-0391). It comes before the pacing gate: the
            // plugin's present stands the fallback down below, so the gate is
            // left no deferral to consume.
            if let Some(owned) = scene_plugin.own_frame(ui_runtime, raster) {
                return (
                    WakeAction::Skip,
                    now,
                    None,
                    Some(owned),
                    ui_runtime.presentation_is_seen(presentation),
                );
            }

            // The device's next rebuild is a dirty source as well as a wake
            // deadline: a deadline the hook wakes the loop for but this
            // predicate ignores would reach `WakeAction::Skip` and never run
            // the turn that rebuilds. The pacing deferral is read once: `gate`
            // consumes a due deadline.
            let fallback_gate = fallback.gate(now);
            let dirty = frame_is_dirty(
                inbox_redraw,
                ui_runtime.needs_redraw(),
                PendingWork::of(ui_runtime),
                merge_wake_deadlines(raster_deadline, first_reveal.next_deadline()),
                fallback_gate,
            );
            // Frames are off while no window is seen, but a covered window
            // whose timed request this wake serves runs the frame it owes its
            // kept surface (ADR-0389).
            let action = wake_action(
                ui_runtime.runs_frames(),
                dirty,
                scheduler.is_frame_scheduled(),
                fallback_gate,
            );
            (
                action,
                now,
                ui_runtime
                    .window_display(presentation)
                    .and_then(|display| display.color),
                None,
                ui_runtime.presentation_is_seen(presentation),
            )
        });

        // The plugin's scene is on the window: a presented frame for its
        // pacing and its first reveal, and the runtime's background work runs
        // in place of the widget frame. The reveal runs platform code, so
        // each is contained and the first panic resumes once both ran.
        if let Some(owned) = plugin_frame {
            let mut caught = FirstPanic::new();
            caught.contain(|| self.uncovered.follow(ui_runtime, presentation));
            // A plugin's scene is not presented through the window's swap
            // mode, so its present arms no refresh pacing.
            let _paced =
                caught.contain(|| self.after_presented(crate::app::runner::run_now(), None));
            let _served = caught.contain(|| owned.finish(ui_runtime, &self.raster));
            // No widget frame runs while the plugin draws, which may be for
            // as long as the window lives: a window opened through
            // `Windows` is answered at the plugin's first scene on it.
            caught.contain(|| first_frame_ran(&mut self.first_mount));
            caught.resume();
            return false;
        }

        self.raster.show_for(ui_runtime, action);
        match action {
            WakeAction::Skip => {
                // What the wake's settlements left of a GPU panic of a frame
                // the raster thread finished is reported though no frame runs.
                self.raster.report_frame_panic(ui_runtime);
                return true;
            }
            WakeAction::PumpBackground => {
                // Frames disabled (Hidden/Paused/Detached): service owner
                // commands, async tasks, and input deadlines without a visual
                // frame. `pump_background` clears the frame latch before
                // polling so accepted work can request another owner wake.
                ui_runtime.pump_background();
                // A hidden window reports what its earlier frames left.
                self.raster.report_frame_panic(ui_runtime);
                return false;
            }
            WakeAction::Render => {}
        }

        // The frame: `UiRuntime::pump` at `now` through the window's slot,
        // after the application's rebuild request, a changed display colour
        // profile (HDR switched, a move to another monitor, ADR-0256 §6) and
        // a turn of the executor (`RasterSlot::pump`). A window that cannot
        // be seen, as the runtime or its window says now (an observation can
        // still wait in the owner's queue), is hidden again after its owed
        // frame, even when the frame unwinds.
        let mut caught = FirstPanic::new();
        let presented = caught.contain(|| self.raster.pump(ui_runtime, now, display_color));
        // The pump ran the widget frame that builds the root, to its end or
        // a panic, and the frame failures it reported reached the window's
        // first mount: an open through `Windows` is answered. Only this frame
        // and the scene plugin's answer it; a wake whose frames are off,
        // whose gate skips or whose gate panics builds nothing.
        caught.contain(|| first_frame_ran(&mut self.first_mount));
        // Before the window is first seen.
        caught.contain(|| self.uncovered.follow(ui_runtime, presentation));
        caught.contain(|| {
            let window_seen = self
                .reveal_window
                .upgrade()
                .is_none_or(|window| window.state().is_seen());
            if !seen || !window_seen {
                self.raster.show(ui_runtime, false);
            }
        });
        caught.resume();
        let presented = presented.expect("BUG: the frame ran when no panic resumed");

        // Frame-pacing fallback (ADR-0353). A frame that reached `present()`
        // needs no bound: the next one waits for the swap chain's room, held
        // back by the host or in its acquire. A frame that did not present
        // leaves that room as it was, so with a ticker still asking for frames
        // nothing would pace the loop; the deferral bounds it to one pipeline
        // pass per display period, as a wake deadline rather than a sleep.
        let keeps_gate_open = keeps_frame_gate_open(
            ui_runtime.needs_redraw(),
            ui_runtime.scheduler().is_frame_scheduled(),
            ui_runtime.has_pending_work(),
        );
        let pace_now = crate::app::runner::run_now();
        // The deferred first reveal: handed to the window on the first
        // presented frame, or at the fallback bound after a frame that ran
        // and presented nothing (`FirstReveal`). A frame a raster thread
        // still holds is neither: its settlement wakes and paces the window.
        match after_pump(presented, self.raster.has_pending(), keeps_gate_open) {
            AfterPump::Presented => {
                self.after_presented(pace_now, Some((&*ui_runtime, presentation)));
            }
            AfterPump::Held => {}
            AfterPump::NotPresented { defer } => {
                if defer {
                    let deadline =
                        self.deadlines
                            .defer_after_no_present(ui_runtime, presentation, pace_now);
                    tracing::trace!(
                        target: "flui.pace",
                        event = "fallback_armed",
                        in_us = deadline.saturating_duration_since(pace_now).as_micros() as u64,
                        "frame presented nothing with the gate open; deferring the next \
                         ticker wake"
                    );
                } else {
                    self.deadlines.settle_after_no_present();
                }
                // The reveal runs platform code: after the deferral is
                // armed, so a panic there leaves the wake paced.
                if first_reveal.after_frame(false, pace_now) {
                    self.reveal();
                }
            }
        }
        false
    }
}

/// The window's first frame that shows its content ran: its widget frame
/// through the pump, or the scene plugin's in its place. A window opened
/// through `Windows` has its open answered at the next owner turn; later
/// frames find `first_mount` empty.
fn first_frame_ran(first_mount: &mut Option<Rc<super::window_host::FirstMount>>) {
    if let Some(mount) = first_mount.take() {
        mount.frame_ran();
    }
}
