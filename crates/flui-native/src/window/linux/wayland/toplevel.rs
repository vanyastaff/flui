//! `WaylandWindow`, the `PlatformWindow` over the protocol objects.

mod dispatch;
mod export;
mod popups;
mod record;
mod role;
#[cfg(any(test, feature = "testing"))]
mod said;
mod surface;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::rc::Weak as RcWeak;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::input::capabilities::InputCapabilities;
use flui_platform::popup::PopupArea;
use flui_platform::{
    AdmittedCommand, ApplyError, CloseDecision, Cursor, CursorError, CursorGrab, NormalGeometry,
    PlatformFailure, PlatformTextInput, PlatformWindow, SizeConstraints, Unsupported,
    UnsupportedReason, WindowCapabilities, WindowCommand, WindowExecutionState, WindowExtent,
    WindowFrame, WindowGeometry, WindowHandler, WindowIcon, WindowId, WindowInteraction,
    WindowLevel, WindowMode, WindowOptions, WindowState,
};
use flui_platform::{PortalParent, PortalParentAnswer};
use flui_semantics::platform::PlatformAccessibility;
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1;
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};

use web_time::Instant;

use export::{Exports, PendingExport};
use popups::Popups;
use record::{CompositorState, Stage, ToplevelRecord};
use role::{RoleMaker, Roles, ShownToplevels};
use surface::{PresentedTo, SurfaceHandle, WaylandDisplay, WaylandRedraw, WaylandSurface};

use super::activation::{TokenPurpose, TokenRequest, token_requests};
use super::client_frame::surfaces::{ClientFrame, FrameGlobals, FrameRecord, TitleFonts};
use super::client_frame::{self, Action, Frame, FramelessChrome, Look, Offers};
use super::configure::{
    Activation, Sizing, ToplevelStates, capabilities, clamp, icon_reported, pointer_reported,
    popups_reported, protocol_extent, screen_reported,
};
use super::decoration::{CurrentDrawer, Decoration};
use super::frame::{Overdue, Sight, first_live};
use super::icon;
use super::presented;
use super::scale::{self, BufferScale, ScaleTold, buffer_scale};
use super::screen::{Inhibitor, LitOutput};
use crate::executor::NativeExecutor;
use crate::host::{self, ScreenBounds, WindowFacets, WindowPositions};
use crate::host_window::{CoreHostWindow, HostWindow, OwnerThreadToken};
use crate::owner::OpenWindowError;
use crate::owner::frame_hold::FrameHold;
use crate::owner::frame_timing::{frame_request_now, frame_request_of};
use crate::owner::linux::PortalSlot;
use crate::owner::linux::wayland::activation::ActivationToken;
use crate::owner::linux::wayland::{
    DragWindow, LastInput, LiveOutputs, LoopWaker, LoopWindow, OutputFacts, OutputName,
    PointerOffer, PresentationTime, SeatInput, SeatWindow, ToplevelIcons, WaylandDisplays,
    WaylandDrag, WaylandInput, WaylandLoop, WaylandState, WindowSeed, WindowTable,
};
use crate::owner::window_delivery::{Publication, WindowDelivery};
use crate::text::WindowTextInput;
use crate::window::linux::class::AppClass;
use crate::window::linux::desktop_idle::BusyDesktop;
use crate::window::screen_on::ScreenOn;
use crate::window::state::{
    MODE_ANSWER_LIMIT, ReportedFacts, SampledGeometry, WindowStateCell, not_carried_out,
    system_frame_or_none,
};

/// One window as its window-level positions are made for it
/// (`host::Window::Ref`). No position of the Wayland table needs anything
/// of the window yet, so it carries nothing; the text and drag positions
/// add what they read. Public where it is defined, as the host's table
/// names it, and nameable only inside the crate.
pub struct SurfaceRef(());

impl std::fmt::Debug for SurfaceRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceRef").finish_non_exhaustive()
    }
}

/// What the owner thread keeps of a window and changes.
struct AppliedState {
    title: String,
    sizing: Sizing,
    constraints: SizeConstraints,
    resizable: bool,
    /// The compositor configured the window at least once.
    configured: bool,
    /// The window asked for normal mode out of fullscreen, and leaves a
    /// maximized mode the compositor puts it back in.
    leaving_maximized: bool,
    /// The icon the window was given; `None` for the desktop entry's.
    icon: Option<WindowIcon>,
    /// The window last asked for a frame.
    decoration_requested: bool,
    /// The compositor answered that request.
    decoration_answered: bool,
    /// The title bar of the application's the window asked for, which asks
    /// the compositor for no frame and keeps the margins of its own.
    app_title_bar: Option<flui_platform::AppTitleBar>,
    /// The title bar's height the size limits were last sent with.
    limits_header: f64,
    /// The window geometry last sent, once the window drew a frame of its
    /// own: from then on it is kept current.
    geometry: Option<client_frame::Rect>,
    told: CompositorState,
}

impl AppliedState {
    /// The window's frame as asked for and answered; `draws_own` where
    /// the window can draw a frame of its own.
    const fn decoration(&self, offered: bool, draws_own: bool) -> Decoration {
        Decoration {
            offered,
            draws_own,
            requested: self.decoration_requested,
            told: self.told.frame,
            answered: self.decoration_answered,
        }
    }

    /// The frame the window draws itself with `states` and its content
    /// now; `None` where it draws none. Around a title bar of the
    /// application's it is the margins alone.
    fn own_frame(
        &self,
        decoration: Decoration,
        states: ToplevelStates,
        viewported: bool,
    ) -> Option<Frame> {
        let app_margins = decoration.app_margins(self.app_title_bar.is_some());
        (app_margins || decoration.drawer() == CurrentDrawer::Client).then_some(Frame {
            content: self.sizing.content(),
            states,
            resizable: self.resizable,
            offers: Offers::from(self.told.wm),
            title_bar: !app_margins,
            viewported,
        })
    }

    /// The height of the title bar the window draws itself above its
    /// content with `states`, in logical pixels; zero where it draws none.
    fn own_header(&self, decoration: Decoration, states: ToplevelStates, viewported: bool) -> f64 {
        self.own_frame(decoration, states, viewported)
            .map_or(0.0, |frame| frame.header())
    }

    /// Hold `toplevel` to the window's size limits: its constraints, or its own
    /// size both ways where it is not resizable, each the content's plus the
    /// title bar the window draws itself, as the limits bound the window
    /// geometry.
    fn send_limits(&self, toplevel: &XdgToplevel) {
        let extent = |size: Option<Size<f64>>| {
            size.map_or((0, 0), |size: Size<f64>| {
                let height = protocol_extent(size.height);
                (
                    protocol_extent(size.width),
                    if height > 0 {
                        height.saturating_add(client_frame::rounded(self.limits_header))
                    } else {
                        height
                    },
                )
            })
        };
        let constraints = self.constraints;
        let (min, max) = if self.resizable {
            (
                extent(constraints.min.map(flui_platform::WindowExtent::get)),
                extent(constraints.max.map(flui_platform::WindowExtent::get)),
            )
        } else {
            let own = extent(Some(self.sizing.own_size(constraints)));
            (own, own)
        };
        toplevel.set_min_size(min.0, min.1);
        toplevel.set_max_size(max.0, max.1);
    }

    /// The frame the window reports: the application's title bar where
    /// the window draws the margins around it, otherwise whether it has
    /// a frame at all.
    fn reported_frame(&self, decoration: Decoration) -> WindowFrame {
        match self.app_title_bar {
            Some(bar) if decoration.app_margins(true) => WindowFrame::AppTitleBar(bar),
            _ => system_frame_or_none(decoration.decorated()),
        }
    }
}

/// The Wayland window: an `xdg_toplevel` the owner thread holds. See the
/// module docs. Public where it is defined, as the host's table names
/// it, and nameable only inside the crate.
pub struct WaylandWindow {
    id: WindowId,
    record: Arc<ToplevelRecord>,
    delivery: Rc<WindowDelivery>,
    state: Arc<WindowStateCell>,
    facets: WindowFacets,
    surface: Arc<SurfaceHandle>,
    /// The window's role, while it is shown.
    roles: RefCell<Option<Roles>>,
    /// What its role is made with, each time it is shown.
    maker: RoleMaker,
    /// The window it belongs to, whose toplevel is its parent.
    owner: Option<WindowId>,
    /// Its popups on surfaces of their own.
    popups: Popups,
    /// Whether the window is asked to be shown; its role follows at the
    /// owner's turn ([`Self::settle_role`]).
    visible: Cell<bool>,
    /// The handler was told to let go of its swap chain, and has not been told
    /// to make another.
    surface_released: Cell<bool>,
    /// The output it goes fullscreen on as it is next shown, if it is shown
    /// fullscreen: where it was opened to be, or was as it hid. `None` leaves the
    /// compositor to choose.
    opens_on: Cell<Option<OutputName>>,
    /// The windows it owns are to be named its own once it is mapped.
    adopts: Cell<bool>,
    connection: Connection,
    queue: QueueHandle<WaylandState>,
    displays: Arc<dyn WaylandDisplays>,
    portal: PortalSlot,
    table: RcWeak<WindowTable>,
    waker: Weak<LoopWaker>,
    viewported: bool,
    /// The compositor offers to draw the window's frame.
    offers_decorations: bool,
    /// What the window draws a frame of its own with; `None` where the
    /// compositor offers no subsurfaces or shared memory.
    frame_globals: Option<FrameGlobals>,
    /// The frame the window draws itself, made the first time it draws
    /// one.
    client_frame: RefCell<Option<ClientFrame>>,
    /// What the pointer does over that frame, which the seats' input
    /// records.
    frame_record: Rc<FrameRecord>,
    /// The fonts its title is drawn with, shared by the host's windows.
    title_fonts: TitleFonts,
    /// The loop's background work, which reads the host's fonts.
    executor: NativeExecutor,
    /// `wp_presentation`, through which the window's surface target asks
    /// when each commit is shown; `None` where the compositor tells
    /// nothing.
    presentation: Option<PresentationTime>,
    /// What the window asks the compositor to activate it through; `None`
    /// where it takes no activation request.
    activation: Option<XdgActivationV1>,
    /// What the window gives the compositor its icon through; `None` where
    /// it takes none.
    icons: Option<ToplevelIcons>,
    /// What the window keeps its outputs lit through (`idle-inhibit`); `None`
    /// where the compositor keeps none, and the desktop's session is asked.
    idle_inhibit: Option<ZwpIdleInhibitManagerV1>,
    screen_on: ScreenOn<LitOutput>,
    /// The class the window carries as its app id, by which the desktop's
    /// session knows who asks.
    class: AppClass,
    /// What the window exports itself through for a portal's request
    /// (`xdg-foreign`); `None` where the compositor offers no exporter.
    exporter: Option<ZxdgExporterV2>,
    /// The exports requests still hold, which the window's close releases.
    exports: Arc<CrossThreadMutex<Exports>>,
    /// The last user input, which an activation token names.
    last_input: LastInput,
    live: LiveOutputs,
    /// The seats' input, which the window joined as it opened.
    input: Rc<dyn WaylandInput>,
    /// Drag and drop, which the window joined as it opened.
    drag: Rc<dyn WaylandDrag>,
    applied_state: RefCell<AppliedState>,
    /// The host's shown windows, this one among them while it has its role.
    toplevels: ShownToplevels,
    closed: Cell<bool>,
    /// Whether the accessibility bridge was last told the window is the
    /// active one.
    bridge_focus: Cell<bool>,
    /// The scale the seats' input last drew a theme cursor over the
    /// window for, as the window last told it.
    cursor_scale: Cell<f64>,
    /// Where the accessibility bridge was last told the window is.
    bridge_bounds: Cell<Option<ScreenBounds>>,
    /// What a test draws the window's frames with.
    #[cfg(any(test, feature = "testing"))]
    shm: Option<wayland_client::protocol::wl_shm::WlShm>,
}

impl std::fmt::Debug for WaylandWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandWindow")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The window's state as `applied_state` and the compositor describe it.
struct Sample<'a> {
    applied_state: &'a AppliedState,
    displays: &'a dyn WaylandDisplays,
    portal: &'a PortalSlot,
    live: &'a LiveOutputs,
    hovered: bool,
    viewported: bool,
    offers_decorations: bool,
    draws_own: bool,
    reports_presentation: bool,
    activation: Activation,
    /// What the compositor offers for the window's pointer.
    pointer: PointerOffer,
    /// What the window holds of the pointer, as the seats' input holds it.
    cursor_grab: CursorGrab,
    /// The compositor's xdg-shell is version 6 or newer: it tells the window
    /// when it suspends it.
    tells_suspension: bool,
    /// Its popups go on surfaces of their own.
    shows_popups: bool,
    /// The compositor takes an icon of the window's own.
    takes_icon: bool,
    /// The compositor keeps a surface's outputs from idling.
    inhibits_idling: bool,
    /// The window is asked to be shown, and is open.
    visible: bool,
    /// The compositor answered a frame callback of the window's: it
    /// mapped the window at least once.
    shown: bool,
}

impl Sample<'_> {
    /// The output the window is on, and the scale its buffer is drawn at.
    fn output_and_scale(&self) -> (Option<OutputFacts>, BufferScale) {
        let applied_state = self.applied_state;
        let outputs = self
            .displays
            .on_outputs(&applied_state.told.outputs, &|output| {
                self.live.contains(output)
            });
        let scale = buffer_scale(
            self.viewported,
            ScaleTold {
                fractional: applied_state.told.fractional_scale.fractional(),
                preferred: applied_state.told.preferred_scale.ratio(),
                outputs,
            },
            // The content is the one surface drawn at the scale: the
            // frame's title bar spans its width, and its margins are a
            // pixel the viewport stretches (`client_frame::margin_size`).
            applied_state.sizing.content(),
        );
        (outputs.first, scale)
    }

    /// Where the window's popups may go: anywhere the compositor has room on the output it is on.
    fn popup_area(&self, output: Option<OutputFacts>) -> PopupArea {
        output
            .and_then(|output| output.extent)
            .filter(|_| self.shows_popups)
            .map_or(PopupArea::Inside, |output| PopupArea::Compositor { output })
    }

    /// The read these facts make; a size that is no extent costs it its
    /// geometry and nothing else.
    fn state(&self) -> crate::window::state::Sample {
        let applied_state = self.applied_state;
        let entered = first_live(&applied_state.told.outputs, |output| {
            self.live.contains(output)
        });
        let (output, scale) = self.output_and_scale();
        let decoration = applied_state.decoration(self.offers_decorations, self.draws_own);
        let content = applied_state.sizing.content();
        let states = applied_state.sizing.states();
        let mode = crate::window::state::mode_of(states.mode_flags());
        // The outer size is the window's geometry: the content, and the
        // title bar of a frame it draws itself.
        let framed = |content: Size<f64>, states: ToplevelStates| {
            let header = applied_state.own_header(decoration, states, self.viewported);
            Ok::<_, flui_platform::InvalidGeometry>(NormalGeometry::new(
                WindowGeometry::try_new(None, Size::new(content.width, content.height + header))?,
                WindowExtent::try_new(content)?,
            ))
        };
        let geometry = framed(content, states).and_then(|now| {
            Ok(SampledGeometry {
                outer: now.outer(),
                content: now.content_size(),
                // What a maximized or fullscreen window returns to has
                // the title bar the window draws in normal mode.
                normal: (mode != flui_platform::WindowMode::Normal)
                    .then(|| {
                        let returns_to = applied_state.sizing.returns_to(applied_state.constraints);
                        framed(returns_to, ToplevelStates::default())
                    })
                    .transpose()?,
            })
        });
        crate::window::state::Sample::read(geometry, |state| {
            let state = state
                .with_mode(mode)
                .with_visible(self.visible)
                .with_title(Some(applied_state.title.clone()))
                .with_constraints(applied_state.constraints)
                .with_resizable(applied_state.resizable)
                .with_frame(applied_state.reported_frame(decoration))
                .with_display(output.map(|output| output.display))
                .with_popup_area(self.popup_area(output));
            ReportedFacts {
                metrics: scale::metrics(content, scale),
                brightness: self.portal.appearance(),
                insets: flui_platform::WindowInsets::ZERO,
                execution: WindowExecutionState::Running,
                // What the compositor says it draws: a surface it maps (a
                // configured window with a frame) enters an output, and one
                // it does not draw (covered, on a hidden workspace, its
                // outputs off, minimized) is suspended. A configured window
                // the compositor has not shown yet enters no output until it
                // draws its first frame, so it is not occluded: it would
                // otherwise never be given that frame.
                // A hidden window stands nowhere another could cover it.
                occluded: self.visible
                    && Sight {
                        configured: applied_state.configured,
                        shown: self.shown,
                        on_output: entered.is_some(),
                        suspended: states.suspended,
                    }
                    .occluded(),
                hovered: self.hovered,
                // xdg-shell has one `activated` state for both.
                focus: flui_platform::WindowFocus::reported(states.activated, states.activated),
                // The configure says when the user resizes the window by
                // its frame; a move the compositor runs for the user is
                // not read yet (docs/gaps.md).
                interaction: if states.resizing {
                    WindowInteraction::UserResizing
                } else {
                    WindowInteraction::Unknown
                },
                capabilities: popups_reported(
                    screen_reported(
                        icon_reported(
                            pointer_reported(
                                presented::reported(
                                    capabilities(
                                        applied_state.told.wm,
                                        decoration.absence(),
                                        decoration.app_title_bar_absence(),
                                        states,
                                        self.activation,
                                        self.tells_suspension,
                                    ),
                                    self.reports_presentation,
                                ),
                                self.pointer,
                            ),
                            self.takes_icon,
                        ),
                        self.inhibits_idling,
                    ),
                    self.shows_popups,
                ),
                cursor_grab: self.cursor_grab,
                // xdg-shell keeps no window above or below the others.
                level: WindowLevel::Normal,
                // No material: the compositor draws nothing behind the content.
                backdrop: false,
            }
            .onto(state)
        })
    }
}

impl WaylandWindow {
    /// Open a window with `options` from what the loop `owner` seeded,
    /// handing out what `windows` makes of the table's positions.
    fn open(
        owner: &WaylandLoop,
        windows: &WaylandWindows,
        options: &WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<Self>, OpenWindowError> {
        // Refused before an id is taken, for what a command is refused for.
        let flui_platform::OpeningGeometry {
            content,
            constraints,
            ..
        } = options.geometry()?;
        let WindowSeed {
            id,
            protocol,
            displays,
            portal,
            table,
            signal,
            turn,
            waker,
            notices,
            frames,
            input,
            drag,
            executor,
        } = owner.seed()?;
        let record = Arc::new(ToplevelRecord::new());
        let queue = protocol.queue.clone();
        let frame_globals = match (&protocol.subcompositor, &protocol.shm) {
            (Some(subcompositor), Some(shm)) => Some(FrameGlobals {
                compositor: protocol.compositor.clone(),
                subcompositor: subcompositor.clone(),
                shm: shm.clone(),
                viewporter: protocol.viewporter.clone(),
                queue: queue.clone(),
            }),
            _ => None,
        };
        let surface = protocol
            .compositor
            .create_surface(&queue, Arc::clone(&record));

        // A title bar of the application's the window cannot take (it
        // draws no frame of its own) opens with the system's frame; one it
        // takes asks the compositor for none and keeps its own margins.
        let frame = options
            .frame
            .at_open(&<Self as host::Window<WaylandLoop>>::capabilities(
                owner, windows,
            ));
        let decorated_at_open = frame.has_system_title_bar();
        let app_title_bar = match frame {
            WindowFrame::AppTitleBar(bar) => Some(bar),
            _ => None,
        };
        let mut sizing = Sizing::new(clamp(content.get(), constraints));
        // A client cannot open its window minimized: it is minimized once
        // mapped, which needs a frame.
        sizing.keep_mode(options.mode, constraints);
        let size = sizing.content();
        let applied_state = AppliedState {
            title: options.title.clone(),
            sizing,
            constraints,
            resizable: options.resizable,
            configured: false,
            leaving_maximized: false,
            icon: options.icon.clone(),
            decoration_requested: decorated_at_open,
            app_title_bar,
            decoration_answered: false,
            limits_header: 0.0,
            geometry: None,
            told: CompositorState::default(),
        };
        let surface = Arc::new(SurfaceHandle(surface));
        let window = Rc::new(Self {
            id,
            facets: windows.positions.for_window(&SurfaceRef(())),
            delivery: Rc::new(WindowDelivery::counting_frames(
                handler,
                InputCapabilities::UNAVAILABLE,
                frames,
            )),
            // Until the first configure, below: the size asked for, held
            // to the limits asked for.
            state: Arc::new(WindowStateCell::new({
                let asked = flui_platform::WindowExtent::try_new(size)
                    .expect("BUG: a checked size held to checked limits is an extent");
                WindowState::new(WindowGeometry::unplaced(asked), asked)
            })),
            record,
            surface,
            roles: RefCell::new(None),
            maker: RoleMaker::of(&protocol),
            owner: options.owner,
            popups: Popups::default(),
            visible: Cell::new(options.visible),
            surface_released: Cell::new(false),
            opens_on: Cell::new(
                (options.position).and_then(|at| owner.output_for_display(at.display())),
            ),
            adopts: Cell::new(false),
            connection: protocol.connection,
            queue,
            viewported: protocol.viewporter.is_some(),
            offers_decorations: protocol.decoration.is_some(),
            frame_globals,
            client_frame: RefCell::new(None),
            frame_record: Rc::new(FrameRecord::new(portal.clone())),
            title_fonts: windows.title_fonts.clone(),
            executor,
            presentation: protocol.presentation,
            activation: protocol.activation,
            icons: protocol.icons,
            idle_inhibit: protocol.idle_inhibit,
            screen_on: ScreenOn::default(),
            class: windows.class.clone(),
            exporter: protocol.exporter,
            exports: Arc::default(),
            last_input: protocol.last_input,
            live: protocol.live,
            displays,
            portal,
            table,
            waker,
            input,
            drag,
            applied_state: RefCell::new(applied_state),
            toplevels: windows.toplevels.clone(),
            closed: Cell::new(false),
            bridge_focus: Cell::new(false),
            cursor_scale: Cell::new(1.0),
            bridge_bounds: Cell::new(None),
            #[cfg(any(test, feature = "testing"))]
            shm: protocol.shm,
        });
        if options.visible {
            window.give_role();
        }
        window.facets.accessibility.title_changed(&options.title);
        // The input gives the window its capabilities before the handler
        // hears its snapshot, and its input from the compositor's first
        // event.
        let state = Arc::downgrade(&window.state);
        window.drag.attach(DragWindow {
            id,
            surface: window.surface.0.clone(),
            delivery: Rc::clone(&window.delivery),
        });
        window.input.attach(SeatWindow {
            id,
            surface: window.surface.0.clone(),
            delivery: Rc::clone(&window.delivery),
            scale: Arc::new(move || state.upgrade().map_or(1.0, |state| state.published_scale())),
            frame: Rc::clone(&window.frame_record) as _,
            text: Rc::clone(&window.facets.text).seat_text(),
        });
        // From here a failure retires the window like any other close.
        if let Err(error) = owner.roundtrip() {
            window.release();
            return Err(error);
        }
        // The sizes the compositor wants came before the configure; the
        // window's first frame shows the icon with it.
        window.show_kept_icon();
        window.carry_out_protocol();
        // The window's first snapshot holds the first configure; the
        // handler hears nothing before its capability snapshot.
        let _ = window.state.refresh(&window.delivery, || window.sample());
        notices.mark_stale_on_wake(&window.state);
        window
            .delivery
            .publish_through_owner(&window, WaylandWindow::read_state);
        window.delivery.resume_through_signal(&signal, &turn);
        match owner.register(id, Rc::clone(&window) as Rc<dyn LoopWindow>) {
            // The launcher's token activates the first window held once
            // it is shown; a window that failed to open leaves it.
            Ok(launch_token) => {
                if let Some(token) = launch_token {
                    window.record.tokens.lock().grant(token);
                }
            }
            Err(error) => {
                window.release();
                return Err(error);
            }
        }
        Ok(window)
    }

    /// The window's state as the compositor and the owner describe it now.
    fn sample(&self) -> crate::window::state::Sample {
        let applied_state = self.applied_state.borrow();
        Sample {
            applied_state: &applied_state,
            displays: self.displays.as_ref(),
            portal: &self.portal,
            live: &self.live,
            hovered: self.delivery.hovered(),
            viewported: self.viewported,
            offers_decorations: self.offers_decorations,
            draws_own: self.frame_globals.is_some(),
            reports_presentation: self.presentation.is_some(),
            activation: if self.activation.is_some() {
                Activation::Offered
            } else {
                Activation::Missing
            },
            pointer: self.input.pointer_offer(),
            cursor_grab: self.input.pointer_grab(self.id),
            tells_suspension: self.maker.tells_suspension(),
            shows_popups: self.maker.shows_popups(),
            takes_icon: self.icons.is_some(),
            inhibits_idling: self.idle_inhibit.is_some(),
            visible: self.visible.get() && !self.closed.get(),
            shown: self.record.frame_shown.load(Ordering::Acquire),
        }
        .state()
    }

    /// The frame as asked for and answered now.
    fn decoration(&self, applied_state: &AppliedState) -> Decoration {
        applied_state.decoration(self.offers_decorations, self.frame_globals.is_some())
    }

    /// The scale the window's buffers are drawn at now.
    fn buffer_scale(&self, applied_state: &AppliedState) -> BufferScale {
        Sample {
            applied_state,
            displays: self.displays.as_ref(),
            portal: &self.portal,
            live: &self.live,
            hovered: false,
            viewported: self.viewported,
            offers_decorations: self.offers_decorations,
            draws_own: self.frame_globals.is_some(),
            reports_presentation: false,
            activation: Activation::Missing,
            pointer: PointerOffer::default(),
            cursor_grab: CursorGrab::None,
            tells_suspension: false,
            shows_popups: false,
            takes_icon: false,
            inhibits_idling: false,
            visible: false,
            shown: false,
        }
        .output_and_scale()
        .1
    }

    /// Show the frame the window draws itself as it stands now: made the
    /// first time one is drawn, laid out for the content, the states and
    /// what the compositor offers, and drawn again where it changed; and
    /// the window geometry and the size limits that follow from it. Where
    /// the window draws none, a frame it drew is hidden. Returns whether
    /// the content surface needs a commit to show it. No handler runs.
    fn sync_frame(&self) -> bool {
        if self.closed.get() || !self.has_role() {
            return false;
        }
        {
            let applied_state = self.applied_state.borrow();
            let decoration = self.decoration(&applied_state);
            let frameless =
                (applied_state.reported_frame(decoration) == WindowFrame::None).then(|| {
                    FramelessChrome {
                        resizable: applied_state.resizable,
                        maximized: applied_state.sizing.states().maximized,
                        offers: Offers::from(applied_state.told.wm),
                    }
                });
            self.frame_record.set_frameless(frameless);
        }
        let Some(globals) = &self.frame_globals else {
            return false;
        };
        let (frame, scale, title) = {
            let applied_state = self.applied_state.borrow();
            let frame = applied_state.own_frame(
                self.decoration(&applied_state),
                applied_state.sizing.states(),
                self.viewported,
            );
            (
                frame,
                self.buffer_scale(&applied_state),
                applied_state.title.clone(),
            )
        };
        let mut committed = false;
        {
            let mut client_frame = self.client_frame.borrow_mut();
            if client_frame.is_none() && frame.is_some() {
                let fonts = self.title_fonts.get(&self.executor, &self.waker);
                *client_frame = Some(ClientFrame::new(
                    &self.surface.0,
                    globals.clone(),
                    Rc::clone(&self.frame_record),
                    &fonts,
                ));
            }
            if let Some(client_frame) = client_frame.as_mut() {
                let look = Look {
                    dark: self.portal.appearance().is_dark(),
                    active: frame.is_some_and(|frame| frame.states.activated),
                };
                committed = client_frame.update(frame, scale, look, &title);
            }
        }
        // The geometry, once the window drew a frame, is kept current:
        // the compositor holds the last one sent.
        let geometry = frame.map(|frame| frame.geometry()).or_else(|| {
            let applied_state = self.applied_state.borrow();
            applied_state.geometry.map(|_| {
                let content = applied_state.sizing.content();
                client_frame::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: content.width,
                    height: content.height,
                }
            })
        });
        let header = frame.map_or(0.0, |frame| frame.header());
        let (geometry_changed, limits_changed) = {
            let mut applied_state = self.applied_state.borrow_mut();
            let geometry_changed = geometry.is_some() && applied_state.geometry != geometry;
            if geometry_changed {
                applied_state.geometry = geometry;
            }
            let limits_changed = applied_state.limits_header != header;
            applied_state.limits_header = header;
            (geometry_changed, limits_changed)
        };
        if let (true, Some(geometry), Some(roles)) =
            (geometry_changed, geometry, self.roles.borrow().as_ref())
        {
            roles.xdg_surface.set_window_geometry(
                client_frame::rounded(geometry.x),
                client_frame::rounded(geometry.y),
                protocol_extent(geometry.width).max(1),
                protocol_extent(geometry.height).max(1),
            );
        }
        if limits_changed {
            let applied_state = self.applied_state.borrow();
            if let Some(roles) = self.roles.borrow().as_ref() {
                applied_state.send_limits(&roles.toplevel);
            }
        }
        committed || geometry_changed || limits_changed
    }

    /// Carry out what the pointer asked of the window's own frame: a
    /// move, a resize or the window menu with the seat and serial of the
    /// press that asked, a mode, or a close its handler is asked about.
    /// Runs the handler (for a close) with nothing borrowed.
    fn carry_out_frame(&self) {
        let Some(asked) = self.frame_record.take_asked() else {
            return;
        };
        if asked.action == Action::Close {
            #[cfg(any(test, feature = "testing"))]
            self.frame_record.carried(asked.action, asked.serial);
            self.ask_close();
            return;
        }
        let roles = self.roles.borrow();
        let Some(toplevel) = roles.as_ref().map(|roles| &roles.toplevel) else {
            return;
        };
        match asked.action {
            Action::Move => toplevel._move(&asked.seat, asked.serial),
            Action::Resize(edge) => {
                if let Ok(edge) = xdg_toplevel::ResizeEdge::try_from(edge.protocol()) {
                    toplevel.resize(&asked.seat, asked.serial, edge);
                }
            }
            Action::Menu { x, y } => toplevel.show_window_menu(&asked.seat, asked.serial, x, y),
            // A button of the frame asks for a mode as a command does.
            Action::Minimize => {
                self.expect_mode(WindowMode::Minimized);
                toplevel.set_minimized();
            }
            Action::Maximize => {
                self.expect_mode(WindowMode::Maximized);
                toplevel.set_maximized();
            }
            Action::Restore => {
                self.expect_mode(WindowMode::Normal);
                toplevel.unset_maximized();
            }
            Action::Close => {}
        }
        #[cfg(any(test, feature = "testing"))]
        self.frame_record.carried(asked.action, asked.serial);
    }

    /// Read the window again for its state publisher, announcing
    /// nothing: `WindowDelivery::dispatch_state_changed` does.
    fn read_state(&self) -> Publication {
        self.state.refresh(&self.delivery, || self.sample())
    }

    /// The compositor reported a change: read the window again and tell
    /// its handler when the snapshot changed.
    fn refresh_state(&self) {
        self.state.publish_report(&self.delivery, || self.sample());
    }

    /// Carry out what the compositor told the window since the last
    /// turn: take a configure's size, and acknowledge it now or hold it
    /// for the next frame ([`ConfigureCommit`](super::frame::ConfigureCommit)). No handler runs.
    /// Returns whether the compositor asked the window to close.
    fn carry_out_protocol(&self) -> bool {
        // An output the compositor removed while the surface was on it
        // sent no `leave`: it is left here.
        self.record
            .protocol
            .lock()
            .outputs
            .retain(|output| self.live.contains(*output));
        let told = self.record.take();
        let close_requested = told.close_requested;
        let configure = told.configure;
        let (resized, size_only, activated) = {
            let mut applied_state = self.applied_state.borrow_mut();
            let first = !applied_state.configured;
            let states = applied_state.sizing.states();
            if told.frame_answered {
                applied_state.decoration_answered = true;
            }
            applied_state.told = told;
            let decoration = self.decoration(&applied_state);
            let resized = configure.is_some_and(|configure| {
                applied_state.configured = true;
                let constraints = applied_state.constraints;
                // The configure sizes the window geometry: a title bar
                // the window draws itself comes off the content's height.
                let geometry = configure.geometry;
                let frame = applied_state.own_frame(decoration, geometry.states, self.viewported);
                let resized = applied_state.sizing.configure_geometry(
                    geometry,
                    constraints,
                    |width, height| {
                        frame
                            .as_ref()
                            .map_or((width, height), |frame| frame.content_of(width, height))
                    },
                );
                resized || first
            });
            let same_states = applied_state.sizing.states() == states;
            (
                resized,
                !first && same_states,
                applied_state.sizing.states().activated,
            )
        };
        if resized {
            // A configured or resized window needs a frame at its size.
            self.record.asked.ask();
        }
        let frame_changed = self.sync_frame();
        if frame_changed && !self.viewported {
            // Without a viewport the content's next buffer shows them.
            self.record.asked.ask();
        }
        if let Some(configure) = configure {
            // A window that draws next takes a configure that only sizes
            // it up with the frame that lays out at its size
            // ([`ConfigureCommit`]). The first is acknowledged at once,
            // since the window draws nothing before it, and so is one
            // that changes the states: a compositor applies a request that
            // follows it (Weston, `unset_maximized` on the way out of
            // fullscreen, [`Self::leave_restored_maximized`]) only once
            // the states are committed.
            let draws = size_only
                && self.record.asked.since().is_some()
                && !self.applied_state.borrow().sizing.states().suspended;
            if draws {
                self.record.configure_commit.lock().hold(
                    configure.serial,
                    Instant::now(),
                    self.viewported,
                );
            } else {
                self.record.configure_commit.lock().settle();
                self.acknowledge(configure.serial);
                if self.viewported {
                    // The viewport already gives the surface the
                    // configured size, so the commit is valid with the
                    // last buffer; the frame's pieces, synchronized with
                    // it, show with the same commit.
                    self.surface.0.commit();
                }
            }
        } else if frame_changed && self.viewported {
            self.commit_without_frame();
        }
        if let Some(configure) = configure {
            self.leave_restored_maximized(configure.geometry.states);
        }
        if let Some(table) = self.table.upgrade() {
            table.activation(self.id, activated);
        }
        self.tell_bridge(activated);
        self.tell_bridge_bounds();
        if activated {
            self.record.tokens.lock().ask_attention(false);
        }
        self.hand_back_tokens();
        close_requested
    }

    /// Ask the compositor for a token to activate the window with, naming
    /// the last user input the seats reported; the window hands it back
    /// once it comes ([`Self::hand_back_tokens`]). With no input to name, or
    /// one of a seat that is gone, no token brings the focus: the window asks
    /// for the user's attention instead.
    fn ask_activation(&self) -> Result<(), ApplyError> {
        if self.come_forward() {
            self.hand_back_tokens();
            return Ok(());
        }
        let input = self.last_input.latest();
        let asked = match input.filter(|input| input.seat.is_alive()) {
            Some(input) => self.ask_for_token(TokenPurpose::Activation, Some(input)),
            None => self.ask_attention(true),
        };
        if asked {
            Ok(())
        } else {
            Err(not_carried_out(&WindowCommand::Activate))
        }
    }

    /// Whether the window holds a token to come forward with, which it hands back
    /// once it is shown: one it has, or the one the desktop gave as the user chose
    /// something of the application's outside its windows.
    fn come_forward(&self) -> bool {
        let given = (self.table.upgrade()).and_then(|table| table.take_forward());
        let mut tokens = self.record.tokens.lock();
        if let Some(token) = given {
            tokens.grant(token);
        }
        tokens.are_held()
    }

    /// Ask for the user's attention with a token that names no input, or take
    /// the request back while its token is not handed back: from then on the
    /// compositor's mark stands until the window is seen, and the protocol has
    /// no request that takes it off. `false` where the compositor takes no
    /// activation.
    fn ask_attention(&self, asks: bool) -> bool {
        // The window the user is in asks for nothing.
        let asks = asks && !self.applied_state.borrow().sizing.states().activated;
        let needs_token = self.record.tokens.lock().ask_attention(asks);
        !needs_token || self.ask_for_token(TokenPurpose::Attention, None)
    }

    /// Ask the compositor for a token of `purpose` that names `input`;
    /// `false` where it takes no activation.
    fn ask_for_token(&self, purpose: TokenPurpose, input: Option<SeatInput>) -> bool {
        let Some(activation) = &self.activation else {
            return false;
        };
        let asked = (Arc::clone(&self.record), purpose);
        let token = activation.get_activation_token(&self.queue, asked);
        let requests = token_requests(input, Proxy::is_alive);
        for request in requests {
            match request {
                TokenRequest::SetSerial { serial, seat } => token.set_serial(serial, &seat),
                TokenRequest::SetSurface(surface) => token.set_surface(&surface),
                TokenRequest::Commit => token.commit(),
            }
        }
        true
    }

    /// Whether the compositor has shown the window since it has its role.
    fn is_mapped(&self) -> bool {
        let applied_state = self.applied_state.borrow();
        applied_state.configured
            && (applied_state.told.stage == Stage::Entered
                || self.record.frame_shown.load(Ordering::Acquire))
    }

    /// Hand the compositor back the tokens the window was given, each
    /// once, once it has shown the window: a surface it never mapped is
    /// not activated. A window whose compositor takes no activation drops
    /// the launcher's token.
    fn hand_back_tokens(&self) {
        let mapped = self.is_mapped();
        if mapped {
            self.adopt_owned();
        }
        let due = self.record.tokens.lock().take_due(mapped);
        if let Some(activation) = &self.activation {
            #[cfg(any(test, feature = "testing"))]
            {
                let used = u32::try_from(due.len()).unwrap_or(u32::MAX);
                let mut counted = self.record.tokens_counted.lock();
                counted.1 = counted.1.saturating_add(used);
            }
            for token in due {
                activation.activate(token.into_string(), &self.surface.0);
            }
        }
    }

    /// Tell the seats' input when the window publishes another scale than
    /// it last said (the one the input reads a theme cursor's scale
    /// from), so a cursor theme image over it is drawn again for it.
    /// Nothing of the window is borrowed meanwhile.
    fn tell_input_scale(&self) {
        let scale = self.state.published_scale();
        if self.cursor_scale.replace(scale).to_bits() != scale.to_bits() {
            self.input.rescaled(self.id);
        }
    }

    /// Tell the accessibility bridge whether the compositor activates the
    /// window, when that changed since it was last told: a screen reader
    /// follows the active window.
    fn tell_bridge(&self, activated: bool) {
        if self.bridge_focus.replace(activated) != activated {
            self.facets.accessibility.focus_changed(activated);
        }
    }

    /// Tell the accessibility bridge where the content lies in the
    /// window, when that changed since it was last told. The compositor
    /// tells a client nothing of where its window is, so the window is
    /// at the origin and the content below the title bar it draws
    /// itself. Nothing is told before the content has a drawable size.
    fn tell_bridge_bounds(&self) {
        let bounds = {
            let applied_state = self.applied_state.borrow();
            let header = applied_state.own_header(
                self.decoration(&applied_state),
                applied_state.sizing.states(),
                self.viewported,
            );
            let scale = self.buffer_scale(&applied_state);
            scale::metrics(applied_state.sizing.content(), scale)
                .and_then(|metrics| scale::unplaced_bounds(metrics, header))
        };
        if let Some(bounds) = bounds
            && self.bridge_bounds.replace(Some(bounds)) != Some(bounds)
        {
            self.facets.accessibility.bounds_changed(bounds);
        }
    }

    /// A compositor that maximized the window before it went fullscreen
    /// maximizes it again as it leaves: a window on its way to normal mode
    /// leaves that too, once the configure out of fullscreen took effect.
    fn leave_restored_maximized(&self, states: ToplevelStates) {
        {
            let mut applied_state = self.applied_state.borrow_mut();
            if !applied_state.leaving_maximized || states.fullscreen {
                return;
            }
            applied_state.leaving_maximized = false;
        }
        if states.maximized
            && let Some(roles) = self.roles.borrow().as_ref()
        {
            roles.toplevel.unset_maximized();
        }
    }

    /// What holds back the window's next frame at `now`, or would if it were asked for.
    fn next_frame(&self, now: Instant) -> FrameHold {
        let applied_state = self.applied_state.borrow();
        let shows = applied_state.configured && !applied_state.sizing.states().suspended;
        self.record.frame_hold(shows, now)
    }

    /// When the frame the window was asked for starts, `now` for one that does; `None` where
    /// none is, or what it waits for wakes the loop: the compositor, or the present of the
    /// frame under way.
    fn frame_starts_at(&self, now: Instant) -> Option<Instant> {
        if self.closed.get() || self.record.asked.since().is_none() {
            return None;
        }
        match self.next_frame(now) {
            FrameHold::Free => Some(now),
            FrameHold::Until(starts) => Some(starts),
            FrameHold::Compositor => None,
        }
    }

    /// The surface's destination: the content size.
    fn size_surface(&self) {
        let content = self.applied_state.borrow().sizing.content();
        if let Some(viewport) = self
            .roles
            .borrow()
            .as_ref()
            .and_then(|roles| roles.viewport.as_ref())
        {
            set_destination(viewport, content);
        }
    }

    /// Give the compositor `icon`, or back its own with `None`, for the
    /// surface's next commit. Nothing where it takes none or the window
    /// has closed.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`] when the pixels find no shared memory.
    fn show_icon(&self, icon: Option<&WindowIcon>) -> Result<(), PlatformFailure> {
        let roles = self.roles.borrow();
        let (Some(icons), Some(roles)) = (&self.icons, roles.as_ref()) else {
            return Ok(());
        };
        icon::show(icons, &self.queue, &roles.toplevel, icon)
    }

    /// Ask for the window's screen to stay on.
    fn light_output(&self) -> LitOutput {
        match &self.idle_inhibit {
            Some(manager) => LitOutput::Compositor {
                _inhibitor: Inhibitor::of(&self.surface.0, manager, &self.queue),
            },
            None => LitOutput::Session {
                _busy: BusyDesktop::ask(&self.executor, self.class.name()),
            },
        }
    }

    /// Show what a command changed of the frame the window draws itself
    /// (its title, its buttons, whether there is one) with a commit.
    fn show_frame_change(&self) {
        if self.sync_frame() {
            self.commit_or_draw();
        }
    }

    /// Have what the surface was given since its last commit shown: with a
    /// commit of the buffer it last drew, or by the frame that draws the
    /// next one where the window has no viewport.
    fn commit_or_draw(&self) {
        if self.viewported {
            self.commit_without_frame();
        } else {
            self.record.asked.ask();
        }
    }

    /// Commit the surface with the buffer it last drew. With a viewport
    /// the commit also takes up a configure that waits for a frame, since
    /// the viewport gives the surface the configured size whatever the
    /// buffer: a commit that moved the surface without it would apply a
    /// size the compositor has no acknowledgement for.
    fn commit_without_frame(&self) {
        // A hidden window is given all it is asked to be with its role.
        if !self.has_role() {
            return;
        }
        let held = {
            let mut configure = self.record.configure_commit.lock();
            let held = self.viewported.then(|| configure.release()).flatten();
            configure.committed();
            held
        };
        if let Some(serial) = held {
            self.acknowledge(serial);
        }
        self.surface.0.commit();
    }

    /// Acknowledge the configure `serial`, whose size the window already
    /// took, and give the surface that size; the next commit applies both.
    fn acknowledge(&self, serial: u32) {
        if let Some(roles) = self.roles.borrow().as_ref() {
            roles.xdg_surface.ack_configure(serial);
        }
        self.size_surface();
    }

    /// A frame starts: it lays out at the size of the configure held for
    /// it, which is acknowledged now, so the frame's present commits it.
    /// No other frame is on its way, whose present would commit it at the
    /// old size ([`Commits::hold`](super::commits::Commits::hold)).
    fn acknowledge_for_frame(&self) {
        let held = self.record.configure_commit.lock().release();
        if let Some(serial) = held {
            self.acknowledge(serial);
        }
    }

    /// Commit a configure that waited its grace for a frame without one
    /// ([`ConfigureCommit::take_overdue`](super::frame::ConfigureCommit::take_overdue)).
    /// Only a window with a viewport has one: without it the last buffer
    /// would give the surface its old size, so only a frame commits the
    /// configure.
    fn commit_overdue_configure(&self, now: Instant) {
        let overdue = self.record.configure_commit.lock().take_overdue(now);
        match overdue {
            Some(Overdue::Held(serial)) => self.acknowledge(serial),
            Some(Overdue::Acknowledged) => {}
            None => return,
        }
        self.surface.0.commit();
    }

    /// Send the window's size limits, which a commit applies.
    fn send_limits(&self) {
        let applied_state = self.applied_state.borrow();
        if let Some(roles) = self.roles.borrow().as_ref() {
            applied_state.send_limits(&roles.toplevel);
        }
        self.commit_without_frame();
    }

    /// The window asks the compositor for `mode`, which it may answer in
    /// several configures (Weston restores a maximized mode on the way out
    /// of fullscreen): the snapshot keeps the mode the window left until a
    /// configure says `mode`, or for [`MODE_ANSWER_LIMIT`]
    /// (`WindowStateCell::expect_mode`). Every request that changes or
    /// leaves a mode calls it (a mode command, a size given to a window
    /// the compositor sizes, a button of the frame the window draws), one
    /// for the mode the window is in too, so a newer request replaces the
    /// wait of an older one whose configures may still be coming. A
    /// minimize, which no compositor reports, ends the wait.
    fn expect_mode(&self, mode: WindowMode) {
        if mode == WindowMode::Minimized {
            self.state.end_mode_wait();
        } else {
            self.state
                .expect_mode(mode, Instant::now() + MODE_ANSWER_LIMIT);
        }
    }

    /// Ask the compositor to stop sizing the window: out of fullscreen
    /// and out of maximized, for normal mode, which the snapshot waits
    /// for. A compositor that puts a window maximized before fullscreen
    /// back in it as it leaves fullscreen is asked again once it has
    /// (`leaving_maximized`).
    fn leave_compositor_modes(&self) {
        if !self.has_role() {
            self.keep_mode(WindowMode::Normal);
            return;
        }
        self.expect_mode(WindowMode::Normal);
        {
            let mut applied_state = self.applied_state.borrow_mut();
            applied_state.leaving_maximized = applied_state.sizing.states().fullscreen;
        }
        if let Some(roles) = self.roles.borrow().as_ref() {
            roles.toplevel.unset_fullscreen();
            roles.toplevel.unset_maximized();
        }
    }

    /// Ask the handler whether the window closes, as the compositor asked
    /// it to.
    fn ask_close(&self) {
        let record = Arc::downgrade(&self.record);
        let waker = self.waker.clone();
        let decision = self.delivery.dispatch_close_request(move || {
            // Granted after the fact: the owner closes it on its next turn.
            if let Some(record) = record.upgrade() {
                record.close_granted.store(true, Ordering::Release);
            }
            if let Some(waker) = waker.upgrade() {
                waker.wake();
            }
        });
        if decision == CloseDecision::Close {
            self.close();
        }
    }

    /// Close the window: it leaves the loop, its handler hears `closed`,
    /// lets go of what it holds (the renderer and its surface), and then
    /// the role objects are destroyed.
    fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        if let Some(table) = self.table.upgrade() {
            table.forget(self.id);
        }
        // `closed`, a delivery queued ahead of it and the facets' detach
        // run user code. Every step runs whichever one before it panics:
        // `closed` is already set, so nothing later releases what this
        // close skips. The first panic resumes at the end.
        let mut failure = FirstPanic::new();
        self.take_popups(&mut failure);
        self.toplevels.remove(self.id);
        failure.contain(|| self.facets.accessibility.detach());
        failure.contain(|| self.facets.text.detach());
        failure.contain(|| self.delivery.dispatch_close());
        failure.contain(|| self.retire());
        failure.resume();
    }

    /// Leave the seats' input, take down the frame the window drew, let
    /// go of the handler, then destroy the role objects.
    fn retire(&self) {
        // Every step runs whichever one before it panics (the input's or
        // the drag's detach can resume a panic of user code), so the frame
        // and the role objects always go and the handler is always let go
        // of. The first panic resumes at the end.
        let mut failure = FirstPanic::new();
        // Before the window they belong to.
        self.take_popups(&mut failure);
        self.toplevels.remove(self.id);
        // No later request names a serial the closed window took.
        failure.contain(|| self.last_input.surface_gone(&self.surface.0));
        // Before the surface goes, which the inhibitor names.
        failure.contain(|| self.screen_on.let_go());
        // Before the role objects go: no export outlives its toplevel.
        failure.contain(|| Exports::release(&self.exports));
        failure.contain(|| self.input.detach(self.id));
        failure.contain(|| self.drag.detach(self.id));
        if let Some(client_frame) = self.client_frame.borrow_mut().take() {
            failure.contain(|| client_frame.destroy());
        }
        let roles = self.roles.borrow_mut().take();
        let retirement = self.delivery.retirement();
        failure.contain(|| {
            self.delivery.clear_then(move || {
                // The `wl_surface` stays with its last holder either way
                // (`WaylandSurface`'s `keep_past_close`); the fate is
                // settled so that a later keep does nothing.
                let _fate = retirement.settle();
                if let Some(roles) = roles {
                    roles.destroy();
                }
            });
        });
        failure.resume();
    }
}

/// The frame mode a window asks the compositor for.
const fn frame_mode(decorated: bool) -> zxdg_toplevel_decoration_v1::Mode {
    if decorated {
        zxdg_toplevel_decoration_v1::Mode::ServerSide
    } else {
        zxdg_toplevel_decoration_v1::Mode::ClientSide
    }
}

/// `viewport`'s destination: `size`, at least a pixel each way.
fn set_destination(viewport: &WpViewport, size: Size<f64>) {
    viewport.set_destination(
        protocol_extent(size.width).max(1),
        protocol_extent(size.height).max(1),
    );
}

impl Drop for WaylandWindow {
    fn drop(&mut self) {
        // The handler may own the renderer whose swapchain draws to the
        // surface: it lets go first, while the role objects still exist.
        // A delivery queued ahead of the release may panic: the drop
        // still destroys what the window made (a panic out of a drop
        // while unwinding aborts).
        crate::owner::panic_boundary::contain_owner_callback(|| self.delivery.clear());
        self.drop_popups();
        if let Some(client_frame) = self.client_frame.get_mut().take() {
            client_frame.destroy();
        }
        if let Some(roles) = self.roles.get_mut().take() {
            roles.destroy();
        }
    }
}

impl PlatformWindow for WaylandWindow {
    fn id(&self) -> WindowId {
        self.id
    }

    /// Wayland states no gesture distances; the consumer keeps its own.
    fn gesture_geometry(
        &self,
    ) -> Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError> {
        Ok(None)
    }

    /// A Wayland client learns neither where its toplevels stand nor
    /// which is on top.
    fn window_at(&self, _: flui_foundation::geometry::Point<f64>) -> flui_platform::WindowAt {
        flui_platform::WindowAt::Unknown
    }

    /// A toplevel is mapped by the commit of its first frame, so there is
    /// no reveal to defer.
    fn reveal_after_first_frame(&self) {}

    fn request_redraw(&self) {
        if self.delivery.retirement().is_retired() {
            return;
        }
        self.record.asked.ask();
        // Outside a turn of the loop (a test driving it) the wake is what
        // reaches it.
        if let Some(waker) = self.waker.upgrade() {
            waker.wake();
        }
    }

    /// Never asked: the compositor holds a suspended toplevel's frames
    /// (`occluded_surface`), so none drawn while covered runs and none is
    /// owed (ADR-0389).
    fn request_frame_at(&self, _: Option<flui_platform::EventTime>) {}

    fn redraw_requester(&self) -> Arc<dyn flui_platform::RedrawRequester> {
        Arc::new(WaylandRedraw {
            record: Arc::downgrade(&self.record),
            waker: self.waker.clone(),
            retirement: self.delivery.retirement(),
        })
    }

    fn surface_target(&self) -> Arc<dyn flui_platform::SurfaceTarget> {
        Arc::new(WaylandSurface {
            surface: Arc::clone(&self.surface),
            connection: self.connection.clone(),
            queue: self.queue.clone(),
            record: Arc::clone(&self.record),
            retirement: self.delivery.retirement(),
            presentation: self.presentation.clone().map(|time| PresentedTo {
                time,
                reports: self.delivery.presentation_reports(),
            }),
        })
    }

    /// A revision this read publishes is announced at the owner's turn,
    /// never from the read.
    fn state(&self) -> WindowState {
        self.state.read(&self.delivery, || self.sample())
    }

    fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
        if self.closed.get() {
            return Err(ApplyError::Closed);
        }
        let command = command.against(&self.state.published_capabilities())?;
        match command {
            WindowCommand::Close => {
                self.close();
                return Ok(());
            }
            WindowCommand::Popup(command) => {
                self.ask_popup(command);
                return Ok(());
            }
            WindowCommand::SetTitle(title) => {
                if let Some(roles) = self.roles.borrow().as_ref() {
                    roles.toplevel.set_title(title.clone());
                }
                self.facets.accessibility.title_changed(&title);
                self.applied_state.borrow_mut().title = title;
                self.show_frame_change();
            }
            WindowCommand::SetIcon(icon) => {
                self.show_icon(icon.as_ref())
                    .map_err(ApplyError::Platform)?;
                self.applied_state.borrow_mut().icon = icon;
                self.commit_or_draw();
                return Ok(());
            }
            WindowCommand::SetSize(size) => {
                let leave = {
                    let mut applied_state = self.applied_state.borrow_mut();
                    let constraints = applied_state.constraints;
                    applied_state.sizing.request(size.get(), constraints)
                };
                if leave {
                    self.leave_compositor_modes();
                }
                self.size_surface();
                self.send_limits();
                self.record.asked.ask();
            }
            WindowCommand::SetConstraints(constraints) => {
                {
                    let mut applied_state = self.applied_state.borrow_mut();
                    applied_state.constraints = constraints;
                    applied_state.sizing.constrain(constraints);
                }
                self.size_surface();
                self.send_limits();
                self.record.asked.ask();
            }
            WindowCommand::SetResizable(resizable) => {
                self.applied_state.borrow_mut().resizable = resizable;
                self.send_limits();
                self.show_frame_change();
            }
            // Where the compositor offers frames its configure says
            // whether it draws one; a frame it leaves to the window, and
            // every frame where it offers none, the window draws itself.
            WindowCommand::SetFrame(frame) => {
                let decorated = frame.has_system_title_bar();
                let roles = self.roles.borrow();
                if let Some(decoration) = roles.as_ref().and_then(|roles| roles.decoration.as_ref())
                {
                    decoration.set_mode(frame_mode(decorated));
                    drop(roles);
                    // What the compositor said before this request
                    // answers the one before it.
                    self.record.protocol.lock().request_frame_mode();
                    self.applied_state.borrow_mut().decoration_answered = false;
                } else if self.offers_decorations {
                    // Hidden: the compositor is asked as the window is
                    // shown, and has not said who draws this one.
                    drop(roles);
                    self.record.protocol.lock().frame = None;
                    self.applied_state.borrow_mut().told.frame = None;
                } else if self.frame_globals.is_none() {
                    return Err(not_carried_out(&WindowCommand::SetFrame(frame)));
                } else {
                    drop(roles);
                }
                {
                    let mut applied_state = self.applied_state.borrow_mut();
                    applied_state.decoration_requested = decorated;
                    applied_state.app_title_bar = match frame {
                        WindowFrame::AppTitleBar(bar) => Some(bar),
                        _ => None,
                    };
                }
                self.show_frame_change();
            }
            // The compositor's requests follow at the owner's turn, once the
            // handler has let go of what it draws with.
            WindowCommand::Hide | WindowCommand::Show => {
                let shows = command == WindowCommand::Show;
                if !self.visible.replace(shows) && shows {
                    self.come_forward();
                }
                if let Some(waker) = self.waker.upgrade() {
                    waker.wake();
                }
            }
            WindowCommand::SetMode(WindowMode::Normal) => self.leave_compositor_modes(),
            WindowCommand::SetMode(mode) if !self.has_role() => self.keep_mode(mode),
            WindowCommand::SetMode(mode) => {
                self.expect_mode(mode);
                let fullscreen = {
                    let mut applied_state = self.applied_state.borrow_mut();
                    applied_state.leaving_maximized = false;
                    applied_state.sizing.states().fullscreen
                };
                let roles = self.roles.borrow();
                let Some(toplevel) = roles.as_ref().map(|roles| &roles.toplevel) else {
                    return Err(ApplyError::Closed);
                };
                match mode {
                    WindowMode::Minimized => toplevel.set_minimized(),
                    WindowMode::Maximized => {
                        if fullscreen {
                            toplevel.unset_fullscreen();
                        }
                        toplevel.set_maximized();
                    }
                    WindowMode::Fullscreen => toplevel.set_fullscreen(None),
                    other => return Err(not_carried_out(&WindowCommand::SetMode(other))),
                }
            }
            // Admitted only where the compositor takes activation requests.
            WindowCommand::Activate => self.ask_activation()?,
            WindowCommand::RequestAttention(attention) => {
                if !self.ask_attention(attention.is_some()) {
                    return Err(not_carried_out(&WindowCommand::RequestAttention(attention)));
                }
                return Ok(());
            }
            // Admission passes `false` alone: a compositor lets no window keep
            // itself out of what it shares.
            // Nor does a desktop turn the screen for a window.
            WindowCommand::ExcludeFromCapture(false) | WindowCommand::HoldOrientation(None) => {
                return Ok(());
            }
            WindowCommand::KeepScreenOn(on) => {
                return self.screen_on.keep(on, || Ok(self.light_output()));
            }
            // The seats' input constrains the pointer of the seat whose
            // keyboard is in the window; one in no seat's keyboard holds
            // nothing.
            // A refusal (a compositor that withdrew the constraint
            // globals) leaves the hold the window had ended, which the
            // snapshot says before the refusal is answered.
            WindowCommand::SetCursorGrab(grab) => {
                if let Err(refused) = self.input.hold_pointer(self.id, grab) {
                    self.refresh_state();
                    return Err(ApplyError::Platform(refused));
                }
            }
            // xdg-shell has no levels: every window is at the normal one.
            WindowCommand::SetLevel(WindowLevel::Normal) => {}
            // `admit` refuses what a Wayland window cannot do.
            other => return Err(not_carried_out(&other)),
        }
        // After the command's requests: what the window decides itself
        // shows now, what the compositor decides with its configure.
        self.refresh_state();
        Ok(())
    }

    /// The cursor is the seats' input's, which shows it while the pointer
    /// is over the window: a system cursor through `cursor-shape` or the
    /// theme, an image as a buffer on the pointer's cursor surface, a
    /// hidden one as no surface.
    fn set_cursor(&self, cursor: &Cursor) -> Result<(), CursorError> {
        self.input.set_cursor(self.id, cursor)
    }

    /// A Wayland compositor takes no refresh-rate request.
    fn set_frame_rate_hint(&self, _hint: flui_platform::FrameRateHint) -> Result<(), Unsupported> {
        Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
    }

    /// The chrome regions answer the presses on a title bar of the
    /// application's (ADR-0286 §11); the system's edge gestures a region
    /// keeps out are none a Wayland compositor lets a window exclude.
    fn set_input_regions(
        &self,
        regions: &[flui_platform::input::regions::InputRegion],
    ) -> Result<(), Unsupported> {
        if self.closed.get() {
            return Err(Unsupported::new(UnsupportedReason::NoWindow));
        }
        let scale = self.state.published().metrics.map_or(
            DevicePixelRatio::ONE,
            flui_foundation::geometry::WindowMetrics::scale,
        );
        self.frame_record.set_regions(regions, scale);
        Ok(())
    }

    fn text_input(&self) -> Option<Rc<dyn PlatformTextInput>> {
        self.facets
            .text
            .window_text_input()
            .and_then(WindowTextInput::ime)
    }

    fn haptics(&self) -> Option<Rc<dyn flui_platform::haptics::PlatformHaptics>> {
        Some(Rc::clone(&self.facets.haptics))
    }

    fn system_chrome(&self) -> Option<Rc<dyn flui_platform::PlatformSystemChrome>> {
        Some(Rc::clone(&self.facets.chrome))
    }

    fn system_navigation(&self) -> Option<Rc<dyn flui_platform::PlatformSystemNavigation>> {
        None
    }

    /// Sessions start from the window under the pointer grab it holds
    /// (`wl_data_source`), where the seats' data devices start any.
    fn drag_source(&self) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
        Rc::clone(&self.drag).source(self.id)
    }

    /// A new export of the window for this one request (`xdg-foreign`):
    /// the answer comes with the compositor's handle, as
    /// `wayland:<handle>`, and holds the export, which its drop releases,
    /// so the handle names the window only while the request lasts. A
    /// compositor with no exporter, or a closed or hidden window, answers no
    /// window.
    fn portal_parent(&self, answer: PortalParentAnswer) {
        match &self.exporter {
            Some(exporter) if self.has_role() => {
                let pending = Arc::new(PendingExport::new(
                    answer,
                    self.connection.clone(),
                    Arc::clone(&self.exports),
                ));
                // The proxy is held by the answer once the handle comes;
                // until then the compositor's event reaches it through
                // `pending`.
                let _ = exporter.export_toplevel(&self.surface.0, &self.queue, pending);
            }
            _ => {
                answer.answer(PortalParent::none());
            }
        }
    }
}

impl CoreHostWindow for WaylandWindow {
    fn window_delivery(&self) -> &WindowDelivery {
        &self.delivery
    }
}

impl HostWindow for WaylandWindow {
    /// The host holds a suspended toplevel's frames until it is shown.
    fn occluded_surface(&self) -> flui_platform::OccludedSurface {
        flui_platform::OccludedSurface::Discarded
    }

    fn accessibility(&self) -> Option<Rc<dyn PlatformAccessibility>> {
        Some(Rc::clone(&self.facets.accessibility) as _)
    }

    fn capture_text_sizing(
        &self,
        _owner: OwnerThreadToken,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        self.facets.text.capture_sizing()
    }

    fn text_store_host(
        &self,
        _owner: OwnerThreadToken,
    ) -> Option<Rc<dyn flui_platform::text::store::TextStoreHost>> {
        self.facets
            .text
            .window_text_input()
            .and_then(WindowTextInput::store_host)
    }
}

impl LoopWindow for WaylandWindow {
    fn settle(&self) {
        if self.closed.get() {
            return;
        }
        self.settle_role();
        if self.closed.get() {
            return;
        }
        let close_requested = self.carry_out_protocol();
        self.refresh_state();
        self.tell_input_scale();
        // A popup's owner that panics leaves the request to close the window to be asked.
        let mut failure = FirstPanic::new();
        failure.contain(|| self.settle_popups());
        if close_requested && !self.closed.get() {
            failure.contain(|| self.ask_close());
        }
        failure.resume();
        if self.closed.get() {
            return;
        }
        self.carry_out_frame();
        if self.record.close_granted.swap(false, Ordering::AcqRel) {
            self.close();
        }
        if !self.closed.get() {
            self.commit_overdue_configure(Instant::now());
        }
        let now = Instant::now();
        if self
            .frame_starts_at(now)
            .is_some_and(|starts| starts <= now)
        {
            // A callback past its grace is given up: the present that
            // armed it committed nothing, or the compositor does not draw
            // the window, and the next callback waits longer.
            let begun = self.record.start_frame(self.portal.saves_energy(), now);
            let request = frame_request_of(begun, frame_request_now);
            self.acknowledge_for_frame();
            if self.delivery.dispatch_frame(request) {
                self.record.commits.lock().turns.window_rests();
            }
        }
    }

    fn frame_wait(&self, now: Instant) -> Option<Instant> {
        if self.closed.get() {
            return None;
        }
        // The loop also wakes to commit a configure no frame carried.
        let configure = self.record.configure_commit.lock().deadline();
        [self.frame_starts_at(now), configure]
            .into_iter()
            .flatten()
            .min()
    }

    fn mode_due(&self) -> Option<Instant> {
        self.state.mode_deadline().filter(|_| !self.closed.get())
    }

    fn frame_hold(&self, now: Instant) -> FrameHold {
        // A closed window takes no frame; it holds the loop to nothing.
        if self.closed.get() {
            return FrameHold::Free;
        }
        self.next_frame(now)
    }

    fn request_frame(&self) {
        self.record.asked.ask();
    }

    fn release(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.retire();
    }

    fn activate_forwarded(&self, token: Option<ActivationToken>) {
        if self.closed.get() {
            return;
        }
        match token {
            // Handed back once the window is shown, as the launcher's
            // token of the first window is.
            Some(token) => {
                self.record.tokens.lock().grant(token);
                self.hand_back_tokens();
            }
            None => {
                if let Err(error) = self.ask_activation() {
                    tracing::debug!(
                        ?error,
                        "the compositor takes no activation for a forwarded launch"
                    );
                }
            }
        }
    }
}

/// What the Wayland host's windows share and open with: what every
/// window hands out of the window-level positions. Public where it is
/// defined, as the host's table names it, and nameable only inside the
/// crate.
pub struct WaylandWindows {
    positions: WindowPositions<SurfaceRef>,
    /// The fonts the windows draw their own titles with.
    title_fonts: TitleFonts,
    /// The class every window carries as its app id.
    class: AppClass,
    /// The windows shown now, by which one names its owner.
    toplevels: ShownToplevels,
}

impl std::fmt::Debug for WaylandWindows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandWindows").finish_non_exhaustive()
    }
}

impl WaylandWindows {
    /// What the Wayland host's windows open with: each hands out
    /// `positions` and carries `class` as its app id.
    pub(crate) fn new(positions: WindowPositions<SurfaceRef>, class: AppClass) -> Self {
        Self {
            positions,
            title_fonts: TitleFonts::default(),
            class,
            toplevels: ShownToplevels::default(),
        }
    }
}

impl host::Window<WaylandLoop> for WaylandWindow {
    type Shared = WaylandWindows;
    /// A window by its surface.
    type Ref = SurfaceRef;

    fn open(
        owner: &WaylandLoop,
        shared: &Rc<WaylandWindows>,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        Self::open(owner, shared, &options, handler).map(|window| window as Rc<dyn HostWindow>)
    }

    /// What a window has before its compositor said what it offers.
    fn capabilities(owner: &WaylandLoop, _: &WaylandWindows) -> WindowCapabilities {
        let decoration = Decoration {
            offered: owner.offers_decorations(),
            draws_own: owner.offers_frame_surfaces(),
            requested: true,
            told: None,
            answered: false,
        };
        popups_reported(
            screen_reported(
                icon_reported(
                    pointer_reported(
                        presented::reported(
                            capabilities(
                                None,
                                decoration.absence(),
                                decoration.app_title_bar_absence(),
                                ToplevelStates::default(),
                                if owner.offers_activation() {
                                    Activation::Offered
                                } else {
                                    Activation::Missing
                                },
                                owner.tells_suspension(),
                            ),
                            owner.offers_presentation(),
                        ),
                        owner.pointer_offer(),
                    ),
                    owner.shows_icons(),
                ),
                owner.inhibits_idling(),
            ),
            owner.shows_popups(),
        )
    }

    /// A frame the compositor draws lies outside the window's geometry;
    /// where it offers none, a window draws its own title bar above its
    /// content. Where it offers frames, its answer comes with the
    /// window, so the inset is the frame it is asked for: none.
    fn frame_inset(
        owner: &WaylandLoop,
        _: &WaylandWindows,
        _: flui_foundation::geometry::DevicePixelRatio,
    ) -> Size<f64> {
        if !owner.offers_decorations() && owner.offers_frame_surfaces() {
            Size::new(0.0, client_frame::HEADER)
        } else {
            Size::new(0.0, 0.0)
        }
    }

    /// The connection every window of the host is made on.
    fn display_connection(
        owner: &WaylandLoop,
        _: &WaylandWindows,
    ) -> Arc<dyn flui_platform::DisplayConnection> {
        Arc::new(WaylandDisplay(owner.connection().clone()))
    }
}
