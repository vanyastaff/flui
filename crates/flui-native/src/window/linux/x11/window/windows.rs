//! The X11 platform's windows: the roster the loop reaches them through, opening a window and routing
//! the server's events to it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_platform::capability::{ForwardToken, WayBack};
use flui_platform::{
    Brightness, WindowGeometry, WindowHandler, WindowId, WindowIdMint, WindowMode, WindowOptions,
    WindowState,
};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::present::CompleteNotifyEvent;
use x11rb::protocol::xproto::{
    self, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    PropMode, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

use super::compositing::CompositingManager;
use super::normal_place::NormalPlace;
use super::popups::Popups;
use super::present_events::{CompletionOutcome, PresentEvents, initialize_present};
use super::screen::{LitScreen, initialize_screen_saver};
use super::sync::{SyncCounters, initialize_sync};
use super::to_map::ToMap;
use super::{FixedSize, NativeWindow, Record, WindowAtoms, X11Window};
use crate::executor::NativeExecutor;
use crate::host::WindowPositions;
use crate::host_window::HostWindow;
use crate::input::regions::presses::DOUBLE_CLICK_INTERVAL;
use crate::owner::OpenWindowError;
use crate::owner::OpenWindows;
use crate::owner::frame_hold::FrameHold;
use crate::owner::linux::LinuxPreferences;
use crate::owner::linux::x11::{
    DriverConnection, InputTarget, KeyTypist, LoopWindows, PeerHeard, PeerInterest, PeerSelect,
    PeerWindows, WindowRef, WindowScale, X11Connection, X11Loop,
};
use crate::owner::wake_deadline::FrameCount;
use crate::owner::window_delivery::WindowDelivery;
use crate::owner::window_roster::WindowRoster;
use crate::window::linux::class::AppClass;
use crate::window::linux::desktop_idle::BusyDesktop;
use crate::window::linux::x11::client_process::{ClientProcess, NameEncoding};
use crate::window::linux::x11::hints::wm_hints;
use crate::window::linux::x11::placement::device_extent;
use crate::window::linux::x11::support::{WindowManager, WindowManagerSupport, capabilities};
use crate::window::plan::{FrameInset, OpenPlan};
use crate::window::screen_on::ScreenOn;
use crate::window::state::WindowStateCell;

/// The platform's X11 windows: what they open with and share, and the roster
/// the loop reaches them through.
///
/// Built on the thread that builds the platform, which owns the windows and
/// alone reaches them (ADR-0327 §5). Public where it is defined, as the host's table
/// names it, and nameable only inside the crate.
pub struct X11Windows {
    positions: WindowPositions<WindowRef>,
    pub(super) connection: Arc<X11Connection>,
    /// What a renderer presents the windows on.
    pub(super) driver: Arc<DriverConnection>,
    /// What the platform's features hear of peers' windows, the window
    /// manager's among them, shared with the drag and the loop.
    peers: Rc<PeerWindows>,
    atoms: WindowAtoms,
    /// The class every window carries in `WM_CLASS`.
    class: AppClass,
    /// The machine and process every window names, read once.
    process: ClientProcess,
    /// The server has the SYNC extension, initialised on the connection: each
    /// window makes the counters a synchronised resize waits on.
    synchronises: bool,
    /// The server has the Present extension, initialised on the connection:
    /// each window hears when its frames are shown.
    hears_presents: bool,
    /// The server has a screen saver it suspends for a client.
    suspends_saver: bool,
    /// Where the desktop's session is asked for what the server does not do.
    executor: NativeExecutor,
    /// A window reported when a frame was shown, so the driver's completions
    /// name frames (`WindowManagerSupport::names_presents`).
    names_presents: Cell<bool>,
    /// The screen's compositing manager, whose coming and going changes
    /// whether a window tells a covering.
    compositing: CompositingManager,
    pub(super) roster: WindowRoster<X11Window>,
    /// Issues the id of every window, never one twice.
    ids: WindowIdMint,
    /// A window closed since the loop last asked.
    closed: Cell<bool>,
    frames: FrameCount,
    pub(super) frame_inset: Arc<FrameInset>,
    support: Cell<WindowManagerSupport>,
    /// The window manager's own window (`_NET_SUPPORTING_WM_CHECK`, or the
    /// owner of the screen's `WM_S<n>` selection), whose end the platform hears:
    /// a window manager that is killed changes no property of the root window,
    /// but the server destroys its windows.
    window_manager: Cell<Option<xproto::Window>>,
    /// An event said what the window manager supports may have changed, and
    /// it has not been read since.
    support_unread: Cell<bool>,
    /// A window is marked and has not read itself since.
    pub(super) unread: Cell<bool>,
    /// A window has popups, or was asked for some.
    pub(super) popups_owed: Cell<bool>,
    pub(super) appearance: Cell<Brightness>,
    pub(super) saves_energy: Cell<bool>,
    /// How long the desktop lets a double click take, on a title bar an
    /// application draws as on its content.
    pub(super) double_click: Cell<Duration>,
    /// The window that had the focus last, whether or not it still has: the
    /// one a forwarded launch brings forward.
    last_focused: Cell<Option<WindowId>>,
    /// The time of a launch forwarded while no window was shown: the next
    /// window mapped comes forward at it, as the window the application
    /// shows from the reopen it was asked.
    pub(super) forwarded_activation: Cell<Option<u32>>,
    /// What the desktop gave the application to come forward with, by a service of
    /// its own.
    way_back: RefCell<WayBack>,
}
// Owner-local (ADR-0327 §5): the roster is the owner thread's alone.
static_assertions::assert_not_impl_any!(X11Windows: Send, Sync);

impl std::fmt::Debug for X11Windows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Windows").finish_non_exhaustive()
    }
}

impl X11Windows {
    /// The windows of the connection of `peers`, the table of peers' windows
    /// the platform's features share, each handing out what `positions` make,
    /// with the atoms interned on it, and each carrying `class`, the machine
    /// `uname` names and the process (`ClientProcess`); `executor` serves what
    /// they ask of the desktop's session. Hears the root window's property
    /// changes from here on (the window manager's support and the active
    /// window) and the messages sent to its structure (a window manager
    /// announcing itself, ICCCM §2.8), initialises the extensions the server
    /// has, and reads what the window manager supports.
    pub(crate) fn new(
        positions: WindowPositions<WindowRef>,
        peers: Rc<PeerWindows>,
        driver: Arc<DriverConnection>,
        atoms: WindowAtoms,
        class: AppClass,
        executor: NativeExecutor,
    ) -> Self {
        let connection = Arc::clone(peers.connection());
        // The root window's mask is this connection's: a feature that needs
        // more of the root's events adds them here, since a second
        // `ChangeWindowAttributes` replaces the first.
        let watched = connection
            .xcb()
            .change_window_attributes(
                connection.root(),
                &ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
            )
            .map(x11rb::cookie::VoidCookie::ignore_error);
        if let Err(error) = watched {
            tracing::debug!(%error, "the X11 root window's properties go unheard");
        }
        let compositing =
            CompositingManager::watch(connection.xcb(), connection.root(), atoms.cm_selection);
        let windows = Self {
            positions,
            atoms,
            class,
            process: ClientProcess::read(
                rustix::system::uname().nodename().to_bytes(),
                std::fs::read_link("/proc/self/ns/pid")
                    .ok()
                    .as_deref()
                    .and_then(std::path::Path::to_str),
                std::process::id(),
            ),
            synchronises: initialize_sync(connection.xcb()),
            hears_presents: initialize_present(connection.xcb()),
            suspends_saver: initialize_screen_saver(connection.xcb()),
            executor,
            names_presents: Cell::new(false),
            compositing,
            roster: WindowRoster::default(),
            ids: WindowIdMint::new(),
            closed: Cell::new(false),
            frames: FrameCount::default(),
            frame_inset: Arc::new(FrameInset::default()),
            support: Cell::new(WindowManagerSupport::default()),
            window_manager: Cell::new(None),
            support_unread: Cell::new(false),
            unread: Cell::new(false),
            popups_owed: Cell::new(false),
            appearance: Cell::new(Brightness::Light),
            saves_energy: Cell::new(false),
            double_click: Cell::new(DOUBLE_CLICK_INTERVAL),
            last_focused: Cell::new(None),
            forwarded_activation: Cell::new(None),
            way_back: RefCell::default(),
            connection,
            driver,
            peers,
        };
        windows.read_support();
        windows
    }

    /// The server time a window comes forward at now, where the user chose
    /// something of the application's outside its windows a moment ago; once for each
    /// choice.
    pub(super) fn take_forward(&self) -> Option<u32> {
        match self.way_back.borrow().take_forward(Instant::now())? {
            ForwardToken::X11Time(time) => Some(time),
            _ => None,
        }
    }

    /// Ask for the screen to stay on, for one window.
    pub(super) fn light_screen(&self) -> LitScreen {
        LitScreen::of(
            &self.connection,
            self.suspends_saver,
            BusyDesktop::ask(&self.executor, self.class.name()),
        )
    }

    /// Read which window manager runs and what it supports: its supporting
    /// window, which names itself in turn while a window manager that speaks
    /// EWMH runs, and its `_NET_SUPPORTED`; without one, the owner of the
    /// screen's `WM_S<n>` selection, which every window manager holds (ICCCM
    /// §2.8). The end of the window found is heard from here on.
    fn read_support(&self) {
        let (manager, watched) = match self.extended_manager() {
            Some(check) => (WindowManager::Extended, Some(check)),
            None => match self.selection_owner() {
                Some(owner) => (WindowManager::Icccm, Some(owner)),
                None => (WindowManager::Absent, None),
            },
        };
        let previous = self.window_manager.replace(watched);
        if let Some(previous) = previous.filter(|previous| Some(*previous) != watched) {
            // The window of a window manager that is replaced, or no longer
            // names itself; one the server destroyed took its selection.
            self.forget_window_manager(previous);
        }
        let supported: Vec<u32> = self
            .connection
            .xcb()
            .get_property(
                false,
                self.connection.root(),
                self.atoms.net_supported,
                AtomEnum::ATOM,
                0,
                1024,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| Some(reply.value32()?.collect()))
            .unwrap_or_default();
        // Read with the support, which every change of the compositing
        // manager's selection leaves unread (`route`).
        self.support.set(
            WindowManagerSupport::read(manager, &supported, &self.atoms.support())
                .with_compositing(self.compositing.runs(self.connection.xcb()))
                .with_presents(self.names_presents.get()),
        );
    }

    /// The supporting window of a window manager that speaks EWMH: the one
    /// the root's `_NET_SUPPORTING_WM_CHECK` names, which names itself in
    /// turn, its end heard.
    fn extended_manager(&self) -> Option<xproto::Window> {
        let xcb = self.connection.xcb();
        let atoms = &self.atoms;
        let window_of = |window: xproto::Window| -> Option<xproto::Window> {
            xcb.get_property(
                false,
                window,
                atoms.net_supporting_wm_check,
                AtomEnum::WINDOW,
                0,
                1,
            )
            .ok()?
            .reply()
            .ok()?
            .value32()?
            .next()
        };
        let names_itself = |check: xproto::Window| window_of(check) == Some(check);
        // The property is any client's to write: the root, or a window this
        // connection made, named there is no window manager's, and selecting
        // its events would replace the events the platform hears of it.
        window_of(self.connection.root())
            .filter(|check| self.connection.is_peers(*check))
            .filter(|check| names_itself(*check))
            .filter(|check| self.hear_end_of(*check, names_itself))
    }

    /// The window that owns the screen's `WM_S<n>` selection, which a window
    /// manager holds while it runs (ICCCM §2.8), its end heard.
    fn selection_owner(&self) -> Option<xproto::Window> {
        let owner = || {
            self.connection
                .xcb()
                .get_selection_owner(self.atoms.wm_selection)
                .ok()?
                .reply()
                .ok()
                .map(|reply| reply.owner)
                .filter(|owner| *owner != x11rb::NONE)
        };
        owner()
            .filter(|owner| self.connection.is_peers(*owner))
            .filter(|found| self.hear_end_of(*found, |window| owner() == Some(window)))
    }

    /// Hear the end of `window`, a peer's, which `still` says is the window
    /// manager's: whether it is heard. The window's events are selected once
    /// per window manager. It may go, and its id be given to another client's
    /// window, between the read and the selection, so `still` reads it again
    /// after (as GDK's `fetch_net_wm_check_window` does). Its events are
    /// selected beside what the platform's other features hear there
    /// (`PeerWindows::hear_peer`), and a window found not to be the window
    /// manager's is let go of again.
    fn hear_end_of(
        &self,
        window: xproto::Window,
        still: impl FnOnce(xproto::Window) -> bool,
    ) -> bool {
        if self.window_manager.get() == Some(window) {
            return true;
        }
        // A window whose end goes unheard (a peer's no longer there, one the
        // server refused to select on) names no window manager the platform
        // follows.
        let heard = matches!(
            self.peers.hear_peer(
                window,
                PeerInterest::WindowManager,
                EventMask::STRUCTURE_NOTIFY,
            ),
            PeerHeard::Heard
        );
        if heard && still(window) {
            return true;
        }
        self.forget_window_manager(window);
        false
    }

    /// Stop hearing `window`, no longer the window manager's: what the
    /// platform's other features hear there stays selected.
    fn forget_window_manager(&self, window: xproto::Window) {
        if let PeerSelect::Sent(sent) = self.peers.forget_peer(window, PeerInterest::WindowManager)
        {
            let _: Result<(), _> = sent.map(x11rb::cookie::VoidCookie::ignore_error);
        }
    }

    /// What the window manager supports now. An event that said it may have
    /// changed left it unread: whoever asks first reads it, so nobody in or
    /// after that event's turn acts on what a window manager that went
    /// supported (asks it for the focus, publishes the mode it left).
    pub(super) fn support(&self) -> WindowManagerSupport {
        if self.support_unread.take() {
            self.read_support();
        }
        self.support.get()
    }

    /// The next identity, never one given before.
    fn mint_id(&self) -> Result<WindowId, OpenWindowError> {
        Ok(self.ids.next()?)
    }

    /// The window an X id names now: the last opened, since the server gives
    /// the id of a window it destroyed to a later one.
    fn window_of(&self, xid: xproto::Window) -> Option<Rc<X11Window>> {
        self.roster.find(|window| window.xid == xid)
    }

    /// Take a closing window off the roster.
    pub(super) fn forget(&self, id: WindowId) {
        if let Some(window) = self.roster.remove(id) {
            // The caller holds another handle, so no handler drops here.
            drop(window);
            self.closed.set(true);
        }
    }

    /// Open a window on the owner thread of `owner`, delivering to
    /// `handler`.
    pub(super) fn open(
        self: &Rc<Self>,
        owner: &X11Loop,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        if !owner.is_owner_thread() {
            return Err(OpenWindowError::Unavailable {
                message: "an X11 window opens on the thread that built its platform, which its \
                          handler lives on; another thread opens one through its owner"
                    .into(),
            });
        }
        // Refused before an id is taken, for what a command is refused for.
        let opening = options.geometry()?;
        let constraints = opening.constraints;
        let id = self.mint_id()?;
        let support = self.support();
        // A title bar of the application's opens with the window manager's frame
        // where the window manager cannot move one, so the plan takes that
        // frame's inset.
        let window_capabilities = capabilities(support);
        let frame = options.frame.at_open(&window_capabilities);
        let options = options.frame(frame);
        let snapshot = owner.displays().snapshot().ok();
        let plan = OpenPlan::new(
            &options,
            &opening,
            &window_capabilities,
            snapshot.as_ref(),
            |scale| self.frame_inset.logical(scale),
        );
        let scale = plan.scale;
        let (Some(width), Some(height)) = (
            device_extent(plan.content_size.width, scale),
            device_extent(plan.content_size.height, scale),
        ) else {
            return Err(OpenWindowError::Backend {
                message: format!("{:?} is not a size an X11 window takes", plan.content_size),
            });
        };
        let position = plan
            .position
            .and_then(|at| Some((i16::try_from(at.x).ok()?, i16::try_from(at.y).ok()?)));
        let xcb = self.connection.xcb();
        let failed = |error: &dyn std::fmt::Display| OpenWindowError::Backend {
            message: format!("cannot create an X11 window: {error}"),
        };
        let xid = xcb.generate_id().map_err(|error| failed(&error))?;
        let events = EventMask::STRUCTURE_NOTIFY
            | EventMask::PROPERTY_CHANGE
            | EventMask::FOCUS_CHANGE
            // The keys down as the focus or the pointer comes, or a grab of
            // the keyboard ends.
            | EventMask::KEYMAP_STATE
            | EventMask::VISIBILITY_CHANGE
            | EventMask::EXPOSURE;
        let owner_xid = options
            .owner
            .and_then(|owner_id| self.roster.get(owner_id))
            .map(|owner| owner.xid);
        xcb.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            xid,
            self.connection.root(),
            position.map_or(0, |(x, _)| x),
            position.map_or(0, |(_, y)| y),
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            // No background: the server never clears what a frame drew.
            &CreateWindowAux::new()
                .event_mask(events)
                .background_pixmap(x11rb::NONE),
        )
        .map_err(|error| failed(&error))?
        .check()
        .map_err(|error| failed(&error))?;

        if let Some(parent_xid) = owner_xid {
            let _ = xcb.change_property32(
                PropMode::REPLACE,
                xid,
                AtomEnum::WM_TRANSIENT_FOR,
                AtomEnum::WINDOW,
                &[parent_xid],
            );
        }

        let window_ref = WindowRef { xid, id };
        let facets = self.positions.for_window(&window_ref);
        let capabilities = capabilities(support);
        // Until the first read of the server: the window as it was created, at
        // the place the plan put it on its display, or at none where the plan
        // placed nothing (a display the snapshot lacks, a host that does not
        // place at open) or the place left the server's 16-bit coordinates
        // and the window was created at the root's corner; an empty window
        // where that describes none.
        let placed = position.and(plan.placed);
        let initial = WindowState::new(
            WindowGeometry::try_new(placed, plan.content_size).unwrap_or(WindowGeometry::EMPTY),
            flui_platform::WindowExtent::try_new(plan.content_size).unwrap_or_default(),
        )
        .with_capabilities(capabilities);
        let opens_in = match plan.mode {
            WindowMode::Maximized if support.maximizes => WindowMode::Maximized,
            WindowMode::Fullscreen if support.fullscreen => WindowMode::Fullscreen,
            _ => WindowMode::Normal,
        };
        let input = Rc::clone(owner.input());
        let delivery = Rc::new(WindowDelivery::counting_frames(
            handler,
            input.capabilities(),
            self.frames.clone(),
        ));
        delivery.resume_through_signal(owner.signal(), owner.turn_slot());
        // Before the window is mapped or a renderer knows it: the first
        // present is heard, which says how the driver numbers them.
        let presents = PresentEvents::select(
            xcb,
            xid,
            self.hears_presents,
            delivery.presentation_reports(),
        );
        let window = Rc::new(X11Window {
            id,
            xid,
            connection: Arc::clone(&self.connection),
            driver: Arc::clone(&self.driver),
            atoms: self.atoms,
            windows: Rc::downgrade(self),
            delivery,
            facets,
            cell: Arc::new(WindowStateCell::new(initial)),
            asked: Arc::default(),
            exposed: Cell::new(false),
            doorbell: owner.doorbell().clone(),
            displays: Arc::clone(owner.displays()),
            input,
            drag: Rc::clone(owner.drag()),
            text: Rc::clone(owner.text()),
            input_scale: WindowScale::new(scale),
            record: RefCell::new(Record {
                title: options.title.clone(),
                constraints,
                fixed: (!options.resizable)
                    .then(|| FixedSize::At(Size::new(i32::from(width), i32::from(height)))),
                limits_lifted: false,
                to_map: ToMap::opening(position.is_some()),
                level_asked: None,
                // No title bar of the application's here yet: one asked for
                // opens with the system's frame.
                frame: options.frame,
                shown: options.visible,
                reveal_pending: plan.hidden_until_first_frame,
                minimize_on_map: false,
                viewable: false,
                obscured: false,
                mode: opens_in,
                normal: NormalPlace::new(plan.normal_geometry),
                content: None,
                focus_told: false,
                bounds: None,
                bounds_told: None,
                support,
                scale,
                hints_rescaled: false,
                kept_through_rescale: None,
                resize_increments: None,
                aspect_ratio: None,
                asks_attention: false,
            }),
            unread: Cell::new(false),
            unannounced: Cell::new(false),
            screen_on: ScreenOn::default(),
            popups: Popups::default(),
            closed: Cell::new(false),
            chrome: RefCell::default(),
            counters: self
                .synchronises
                .then(|| SyncCounters::create(xcb))
                .flatten(),
            presents,
            mapped: Cell::new(false),
            resize_sync: RefCell::default(),
            room_wait: RefCell::default(),
            native: Cell::new(NativeWindow::Live),
        });
        owner.notices().mark_stale_on_wake(&window.cell);
        window
            .delivery
            .publish_through_owner(&window, X11Window::publish_at_the_turns_read);

        window.write_properties(position, &self.class, &self.process);
        if let Some(icon) = &options.icon
            && let Err(error) = window.write_icon(Some(icon))
        {
            tracing::warn!(%error, "an X11 window opens without its icon");
        }
        if opens_in != WindowMode::Normal {
            window.map_in_mode(opens_in);
        }
        self.roster
            .add(id, Rc::clone(&window))
            .map_err(drop)
            .expect("BUG: a window's id is minted once");
        let target = InputTarget {
            window: window.window_ref(),
            delivery: Rc::clone(&window.delivery),
            scale: window.input_scale.clone(),
        };
        window.drag.window_opened(target.clone());
        window.text.window_opened(
            window.window_ref(),
            window.input_scale.clone(),
            Rc::clone(&window.facets.text).x11_text(),
            Rc::downgrade(&window.input) as std::rc::Weak<dyn KeyTypist>,
        );
        window.input.window_opened(target);
        // Mapped now unless it waits for its first frame or the application
        // asked for it hidden.
        if options.visible && !plan.hidden_until_first_frame {
            window.mark_map_requested();
            window.map();
        }
        if let Err(error) = xcb.flush() {
            tracing::debug!(%error, "cannot send an X11 window's opening to the server");
        }
        window.refresh_state();
        Ok(window)
    }

    /// The window an event names, and the events that may concern every
    /// window: the root window's, and the end of the window manager's own
    /// window.
    fn route(&self, event: &Event) {
        let root = self.connection.root();
        if let Event::PropertyNotify(property) = event
            && property.window == root
        {
            if self.atoms.concerns_support(property.atom) {
                self.support_unread.set(true);
                self.mark_all();
            } else if property.atom == self.atoms.net_active_window {
                self.mark_all();
            }
            return;
        }
        if let Event::ClientMessage(message) = event
            && message.window == root
            && message.type_ == self.atoms.manager
            && [self.atoms.wm_selection, self.atoms.cm_selection]
                .contains(&message.data.as_data32()[1])
        {
            // A window manager or a compositing manager took the screen's
            // selection (ICCCM §2.8, EWMH).
            self.support_unread.set(true);
            self.mark_all();
            return;
        }
        if self.compositing.changed_by(event) {
            // A compositing manager took the selection, gave it up or went,
            // which announces nothing.
            self.support_unread.set(true);
            self.mark_all();
            return;
        }
        if let Event::DestroyNotify(destroyed) = event
            && Some(destroyed.window) == self.window_manager.get()
        {
            // The window manager went, with or without a word on the root
            // window: nothing it supported stands, and nothing it left on a
            // window says anything.
            self.window_manager.set(None);
            self.support_unread.set(true);
            self.mark_all();
            return;
        }
        if let Event::PresentCompleteNotify(completed) = event {
            self.present_completed(completed);
            return;
        }
        let xid = match event {
            Event::Expose(event) => event.window,
            Event::ConfigureNotify(event) => event.window,
            Event::MapNotify(event) => event.window,
            Event::UnmapNotify(event) => event.window,
            Event::ReparentNotify(event) => event.window,
            Event::DestroyNotify(event) => event.window,
            Event::VisibilityNotify(event) => event.window,
            Event::PropertyNotify(event) => event.window,
            Event::FocusIn(event) | Event::FocusOut(event) => event.event,
            Event::ClientMessage(event) => event.window,
            _ => return,
        };
        if let Some(window) = self.window_of(xid) {
            if matches!(event, Event::FocusIn(_)) {
                self.last_focused.set(Some(window.id));
            }
            window.handle(event);
        }
    }

    /// The server completed a present of a window: a resize that waited for it
    /// is answered. The first one that says when a frame was shown tells every
    /// window that its driver's completions do.
    fn present_completed(&self, completed: &CompleteNotifyEvent) {
        let Some(window) = self.window_of(completed.window) else {
            return;
        };
        // The completion may be of the present a frame sent before has become.
        window.follow_sent_frame();
        match (window.presents).completed(self.connection.xcb(), completed, window.mapped.get()) {
            CompletionOutcome::Nothing => {}
            CompletionOutcome::Taken { present, reported } => {
                window.present_shown(present);
                if reported && !self.names_presents.replace(true) {
                    self.support.set(self.support.get().with_presents(true));
                    self.mark_all();
                }
            }
            CompletionOutcome::NamesNoFrame => {
                window.stop_tracking_presents();
                window.mark_stale();
            }
        }
    }

    /// Every window may differ from its snapshot.
    fn mark_all(&self) {
        for window in self.roster.walk() {
            window.mark_stale();
        }
    }
}

impl X11Window {
    /// Write what the window manager reads as it maps the window: the
    /// protocols the window takes (its close, the ping, and a synchronised
    /// resize where it has counters, which it names), its title, `class` and
    /// the application id it claims, that it takes the input focus, the
    /// machine and the id of its `process` where it has them
    /// (`ClientProcess` decides), type, size hints and decorations.
    fn write_properties(
        &self,
        position: Option<(i16, i16)>,
        class: &AppClass,
        process: &ClientProcess,
    ) {
        let xcb = self.xcb();
        let atoms = &self.atoms;
        let (title, decorated) = {
            let record = self.record.borrow();
            (record.title.clone(), record.frame.has_system_title_bar())
        };
        let claimed = class.application_id().map(|app_id| {
            xcb.change_property8(
                PropMode::REPLACE,
                self.xid,
                atoms.gtk_application_id,
                atoms.utf8_string,
                app_id.as_bytes(),
            )
        });
        let protocols = [
            atoms.wm_delete_window,
            atoms.net_wm_ping,
            atoms.net_wm_sync_request,
        ];
        let protocols = match self.counters {
            Some(_) => &protocols[..],
            None => &protocols[..2],
        };
        let counters = self.counters.map(|counters| {
            xcb.change_property32(
                PropMode::REPLACE,
                self.xid,
                atoms.net_wm_sync_request_counter,
                AtomEnum::CARDINAL,
                &[counters.basic, counters.extended],
            )
        });
        let machine = process.machine().map(|machine| {
            let encoding = match machine.encoding() {
                NameEncoding::Latin1 => u32::from(AtomEnum::STRING),
                NameEncoding::Utf8 => atoms.utf8_string,
            };
            xcb.change_property8(
                PropMode::REPLACE,
                self.xid,
                AtomEnum::WM_CLIENT_MACHINE,
                encoding,
                machine.name(),
            )
        });
        let id = process.id().map(|id| {
            xcb.change_property32(
                PropMode::REPLACE,
                self.xid,
                atoms.net_wm_pid,
                AtomEnum::CARDINAL,
                &[id.get()],
            )
        });
        let written = [
            xcb.change_property32(
                PropMode::REPLACE,
                self.xid,
                AtomEnum::WM_HINTS,
                AtomEnum::WM_HINTS,
                &wm_hints(false),
            ),
            xcb.change_property32(
                PropMode::REPLACE,
                self.xid,
                atoms.wm_protocols,
                AtomEnum::ATOM,
                protocols,
            ),
            xcb.change_property8(
                PropMode::REPLACE,
                self.xid,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                &class.wm_class(),
            ),
            xcb.change_property32(
                PropMode::REPLACE,
                self.xid,
                atoms.net_wm_window_type,
                AtomEnum::ATOM,
                &[atoms.net_wm_window_type_normal],
            ),
        ];
        let failed = written
            .into_iter()
            .chain(claimed)
            .chain(counters)
            .chain(machine)
            .chain(id)
            .find_map(Result::err);
        if let Some(error) = failed {
            tracing::debug!(%error, "cannot set an X11 window's properties");
        }
        self.write_title(&title);
        self.write_size_hints(position);
        if !decorated {
            self.write_decorations(false);
        }
    }
}

impl OpenWindows for X11Windows {
    fn is_empty(&self) -> bool {
        self.roster.is_empty()
    }
}

impl LoopWindows for X11Windows {
    fn peers(&self) -> &Rc<PeerWindows> {
        &self.peers
    }

    fn event(&self, event: &Event) {
        self.route(event);
    }

    fn read_stale(&self) {
        self.driver.settle();
        // Read now if no window asked for it in this turn.
        let _: WindowManagerSupport = self.support();
        let now = Instant::now();
        self.follow_resizes(now);
        self.mark_waits_over(now);
        // Each window follows its state with the roster free:
        // its handler hears `state_changed`, and may open or close windows.
        // One handler's panic leaves the other windows read, and the first
        // goes on after the last.
        let mut failure = FirstPanic::new();
        if self.unread.take() {
            for window in self.roster.walk() {
                // The handle goes inside the containment too: it is the last one
                // of a window a handler closed meanwhile, and letting go of that
                // window lets go of its handler.
                failure.contain(move || {
                    if window.unread.get() {
                        window.follow_state();
                    }
                });
            }
        }
        // A popup goes where its window was just read to be.
        if self.popups_owed.take() {
            for window in self.roster.walk() {
                failure.contain(move || window.settle_popups());
            }
        }
        failure.resume();
    }

    fn wait_deadline(&self) -> Option<Instant> {
        self.earliest_mode_deadline()
            .into_iter()
            .chain(self.earliest_resize_deadline())
            .chain(self.earliest_held_frame(Instant::now()))
            .min()
    }

    fn chrome_event(&self, event: &Event) -> bool {
        let xid = match event {
            Event::XinputButtonPress(event)
            | Event::XinputButtonRelease(event)
            | Event::XinputMotion(event) => event.event,
            _ => return false,
        };
        self.window_of(xid)
            .is_some_and(|window| window.chrome_event(event))
    }

    /// One handler's panic leaves the other windows their frames, and the
    /// first goes on after the last.
    fn deliver_frames(&self) {
        let mut failure = FirstPanic::new();
        for window in self.roster.walk() {
            // The handle goes inside the containment: it may be the last one
            // of a window its handler closed.
            failure.contain(move || window.deliver_frame());
        }
        failure.resume();
    }

    fn wants_frame(&self) -> bool {
        let now = Instant::now();
        self.roster
            .find(|window| window.asked_frame(now) == Some(FrameHold::Free))
            .is_some()
    }

    fn frame_hold(&self) -> Option<FrameHold> {
        self.first_frame_hold(Instant::now())
    }

    fn redraw_for_deadline(&self) {
        for window in self.roster.walk() {
            window.mark_redraw();
        }
    }

    fn take_closed(&self) -> bool {
        self.closed.replace(false)
    }

    fn refresh(&self) {
        self.mark_all();
    }

    fn observe_preferences(
        &self,
        preferences: &dyn LinuxPreferences,
        double_click: Option<Duration>,
    ) {
        // The next frame of each window goes by it.
        self.saves_energy.set(preferences.saves_energy());
        self.double_click
            .set(double_click.unwrap_or(DOUBLE_CLICK_INTERVAL));
        let appearance = preferences.appearance();
        let changed = self.appearance.replace(appearance) != appearance;
        if changed {
            self.mark_all();
        }
    }

    fn frames(&self) -> u64 {
        self.frames.get()
    }

    fn release(&self) {
        for window in self.roster.take_all() {
            window.release();
        }
    }

    fn shows_any(&self) -> bool {
        self.roster.find(X11Window::shown).is_some()
    }

    fn keep_way_back(&self, way_back: WayBack) {
        self.way_back.replace(way_back);
    }

    /// The window that had the focus last comes forward, the one the
    /// runner routes the launch's links to; once it closed or was hidden,
    /// the shown one opened last. Activating a window not mapped yet would not bring it
    /// forward: with none mapped, the time waits for the next window mapped,
    /// the one the application shows from the reopen it was asked, or the
    /// one waiting for its first frame.
    fn activate_forwarded(&self, token: Option<&str>) {
        let time = token
            .and_then(crate::owner::linux::single_instance::startup_time)
            .unwrap_or(x11rb::CURRENT_TIME);
        let window = self
            .last_focused
            .get()
            .and_then(|last| self.roster.get(last))
            .filter(|window| window.shown())
            .or_else(|| self.roster.find(X11Window::shown));
        match window {
            Some(window) if !window.unmapped() => window.activate_at(time),
            _ => self.forwarded_activation.set(Some(time)),
        }
    }
}
