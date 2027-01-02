//! The native X11 host's windows: [`X11Window`], one top-level window on the
//! platform's connection, and [`X11Windows`], the platform's windows, which
//! the loop holds as its `LoopWindows` (`owner::linux::x11`).
//!
//! # What a window publishes
//!
//! A window's snapshot is what the server and the window manager hold, read
//! back, never what the window last asked for: its content's geometry and its
//! place on the root window, the frame around it (`_NET_FRAME_EXTENTS`), its
//! map state, its mode properties (`WM_STATE`, `_NET_WM_STATE`), the input
//! focus and the active window (`_NET_ACTIVE_WINDOW`), asked in one batch and
//! then answered. An event that may change any of them (a configure, a map or
//! unmap, a property, the focus, the visibility) only marks the window; the
//! loop has each marked window read itself once a turn, after the turn's
//! events (`LoopWindows::read_stale`), so a stream of events costs a window
//! one read a turn, and the handler hears `state_changed` for a new revision.
//! Between two reads a handler sees the last snapshot, unless it reads the
//! state itself. What a window honours follows what the window manager
//! supports (`support`), so a window on a server with no window manager
//! neither claims to minimize nor waits for a maximize nobody carries out.
//!
//! # A window manager that goes
//!
//! A window manager that speaks EWMH names a window of its own in
//! `_NET_SUPPORTING_WM_CHECK`; one that speaks only ICCCM owns the screen's
//! `WM_S<n>` selection (ICCCM §2.8), as every window manager does, and keeps
//! `WM_STATE` on the windows it manages. The platform hears the end of that
//! window, or of the selection owner's (`StructureNotify` on it, as GDK
//! selects it in `fetch_net_wm_check_window`): a window manager that was
//! killed or crashed changes no property of the root window, but the server
//! destroys its windows. What it supported is read again then, and every
//! window with it, as it is when a window manager announces itself (the
//! `MANAGER` message to the root). Without a window manager the mode and
//! frame properties on a window are a dead one's
//! (`WindowManagerSupport::kept`): the server maps the windows it had
//! iconified, so a window reads normal, with no frame, and is focused by the
//! server directly. A window manager that answers no
//! `_NET_SUPPORTING_WM_CHECK` still runs: its `WM_STATE` stands and it
//! iconifies, and only what EWMH would say is unknown.
//!
//! # Commands
//!
//! The server carries out the title, the place, the size, the limits, the
//! resize steps and the proportion (`WM_NORMAL_HINTS`), the decorations
//! (`_MOTIF_WM_HINTS`), showing and hiding (mapping and withdrawing); the
//! window manager the modes and the level, asked with the EWMH client
//! messages, or, for a window it does not manage yet (one not mapped), in the
//! window's own `_NET_WM_STATE`, which it reads when it maps the window. A
//! window opened in a mode with no place of its own is mapped only once that
//! property holds it, so it never appears in normal mode first; one with a
//! place appears there and takes its mode next (`to_map`). The cursor and a
//! hold of the pointer
//! are the input's (`LoopInput`), which lets a hold go when the window loses
//! the focus, is unmapped or closes.
//!
//! # Frames
//!
//! A frame request from the owner thread or from any other through the
//! window's redraw requester marks the window and rings the loop's doorbell;
//! the loop delivers the frame on its next turn. A change of the content size
//! asks for one. So does an `Expose`, and that frame's request says the
//! window's content was lost (`FrameRequest::content_lost`): a server no
//! compositing manager redirects the window for keeps no copy of its pixels,
//! so the part of a window that is mapped or uncovered shows what lay there
//! before until a frame draws it again, whether or not anything changed. A
//! window revealed after its first frame takes one at its map: that frame was
//! drawn before the map, into a window the server did not show.
//!
//! # What the window manager asks
//!
//! Beside its close, a window lists `_NET_WM_PING` and, where the server has
//! the SYNC extension, `_NET_WM_SYNC_REQUEST` in `WM_PROTOCOLS`, and names its
//! machine and process (`WM_CLIENT_MACHINE`, and `_NET_WM_PID` where a window
//! manager's id for the process is the same, `client_process::ClientProcess`). A
//! ping goes back to the root, and is sent, as the event loop hears it on the
//! owner thread: a window whose owner hangs answers nothing, and its window
//! manager can offer to end it, as a Wayland compositor can by
//! `xdg_wm_base.ping`. A synchronised resize is answered on the window's XSync
//! counters (`resize_sync::ResizeSync`): once the server shows the frame the loop
//! delivers after it (`presented`), or as that frame's handler returns where
//! nothing will tell when it is shown; at the turn's read when the configure asks
//! no frame and none is on its way.
//!
//! # Close
//!
//! The window manager's close (`WM_DELETE_WINDOW`) asks the handler, which may
//! keep the window open; a [`WindowCommand::Close`] does not ask. Either way
//! the window is withdrawn at once, the handler hears `closed`, the window
//! leaves the platform's table, and the X window is destroyed only once the
//! handler, and with it a renderer whose surface names the window, is let go
//! of. A window destroyed by someone else is closed the same way, with
//! nothing left to destroy.
//!
//! # Identity
//!
//! The server names a window by its X id, which it may give another window
//! once this one is destroyed; the platform names it by a [`WindowId`] it
//! never gives twice. The X id routes an event to the window that holds it
//! now, and is forgotten as the window closes, before the X window is
//! destroyed; everything else names the window by its identity.

mod compositing;
mod manager_hints;
mod mode_wait;
mod normal_place;
mod platform_window;
mod popups;
mod present_events;
mod resize;
mod room;
mod screen;
mod surface;
mod sync;
mod to_map;
mod windows;

use surface::{X11Redraw, X11Surface};
pub use windows::X11Windows;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size, WindowMetrics};
use flui_foundation::panic::FirstPanic;
use flui_platform::input::regions::ResizeEdge;
use flui_platform::{
    ApplyError, AspectRatio, Brightness, CloseDecision, DisplaySnapshot, NormalGeometry,
    PlatformWindow, SizeConstraints, WindowCommand, WindowExtent, WindowFrame, WindowId,
    WindowLevel, WindowMode, WindowPosition, WindowState,
};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::sync::ConnectionExt as _;
use x11rb::protocol::xproto::{
    self, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask,
    InputFocus, MapState, StackMode, UnmapNotifyEvent, Visibility,
};

use self::normal_place::{NormalPlace, resized};
use self::popups::Popups;
use self::present_events::PresentEvents;
use self::screen::LitScreen;
use self::sync::SyncCounters;
use self::to_map::ToMap;
use super::mode::{LevelAtoms, NetWmState, NetWmStateAtoms, WmState, level_of, mode_flags};
use super::placement::{
    FrameExtents, device_extent, display_of, logical_geometry, outer_bounds, window_scale,
    x11_coordinates,
};
use super::resize_sync::{ResizeSync, SyncRequest};
use super::support::{SupportAtoms, WindowManagerSupport, capabilities};
use crate::host::{ScreenBounds, WindowFacets};
use crate::input::regions::ProjectedInputRegions;
use crate::input::regions::presses::{
    ChromePress, ChromePresses, DOUBLE_CLICK_INTERVAL, DoubleClick, PressButton, ResizeBand,
    device_point,
};
use crate::owner::frame_asked::FrameAsked;
use crate::owner::frame_hold::RoomWait;
use crate::owner::linux::x11::{
    Doorbell, DriverConnection, HostDisplays, LoopDrag, LoopInput, LoopText, WindowRef,
    WindowScale, X11Connection,
};
use crate::owner::window_delivery::{NativeFate, Publication, WindowDelivery};
use crate::window::desktop::DisplayFrame;
use crate::window::screen_on::ScreenOn;
use crate::window::state::{
    PublishedState, ReportedFacts, Sample, SampledGeometry, WindowStateCell, mode_of,
    not_carried_out,
};

/// `_NET_WM_STATE` and `WM_STATE` are read this far, in 4-byte units.
const PROPERTY_READ_LENGTH: u32 = 64;

/// `WM_STATE`'s iconic state, which `WM_CHANGE_STATE` asks a window manager
/// for (ICCCM 4.1.4).
const ICONIC_STATE: u32 = 3;

/// The source of a `_NET_WM_STATE` or `_NET_ACTIVE_WINDOW` request: an
/// application (EWMH).
const SOURCE_APPLICATION: u32 = 1;

/// What a `_NET_WM_STATE` request does to the states it names (EWMH).
#[derive(Clone, Copy)]
enum StateAction {
    Remove = 0,
    Add = 1,
}

/// The atoms the windows read and write, as the server numbered them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowAtoms {
    wm_protocols: xproto::Atom,
    wm_delete_window: xproto::Atom,
    wm_state: xproto::Atom,
    wm_change_state: xproto::Atom,
    net_wm_name: xproto::Atom,
    net_wm_icon: xproto::Atom,
    utf8_string: xproto::Atom,
    net_wm_pid: xproto::Atom,
    net_wm_state: xproto::Atom,
    states: NetWmStateAtoms,
    /// The `_NET_WM_STATE` atoms a window's level is kept by.
    levels: LevelAtoms,
    /// The `_NET_WM_STATE` atom of a window that asks for its user.
    demands_attention: xproto::Atom,
    net_active_window: xproto::Atom,
    net_frame_extents: xproto::Atom,
    net_supported: xproto::Atom,
    net_supporting_wm_check: xproto::Atom,
    net_wm_window_type: xproto::Atom,
    net_wm_window_type_normal: xproto::Atom,
    net_wm_window_type_popup_menu: xproto::Atom,
    motif_wm_hints: xproto::Atom,
    /// The application id a window claims (GTK's, which shells read beside
    /// `WM_CLASS`).
    gtk_application_id: xproto::Atom,
    /// The request a window manager moves or resizes a window by, from a press
    /// on a title bar or border the application draws.
    net_wm_moveresize: xproto::Atom,
    /// The screen's `WM_S<n>` selection, which a window manager owns while it
    /// runs (ICCCM §2.8).
    wm_selection: xproto::Atom,
    /// The screen's `_NET_WM_CM_S<n>` selection, which a compositing manager
    /// owns while it runs (EWMH).
    cm_selection: xproto::Atom,
    /// The message a window manager that took the selection sends the root.
    manager: xproto::Atom,
    /// The protocol a window manager asks whether the window's process still
    /// answers by (EWMH).
    net_wm_ping: xproto::Atom,
    /// The protocol a window manager asks for a synchronised resize by.
    net_wm_sync_request: xproto::Atom,
    /// The property naming the counters a synchronised resize waits on.
    net_wm_sync_request_counter: xproto::Atom,
}

impl WindowAtoms {
    /// Intern the atoms on `connection`: every request first, then every
    /// reply.
    ///
    /// # Errors
    /// [`PlatformError::Init`](crate::PlatformError::Init) when the server
    /// does not answer.
    pub(crate) fn intern(connection: &X11Connection) -> Result<Self, crate::PlatformError> {
        const NAMES: [&[u8]; 30] = [
            b"WM_PROTOCOLS",
            b"WM_DELETE_WINDOW",
            b"WM_STATE",
            b"WM_CHANGE_STATE",
            b"_NET_WM_NAME",
            b"_NET_WM_ICON",
            b"UTF8_STRING",
            b"_NET_WM_PID",
            b"_NET_WM_STATE",
            b"_NET_WM_STATE_HIDDEN",
            b"_NET_WM_STATE_MAXIMIZED_HORZ",
            b"_NET_WM_STATE_MAXIMIZED_VERT",
            b"_NET_WM_STATE_FULLSCREEN",
            b"_NET_WM_STATE_ABOVE",
            b"_NET_WM_STATE_BELOW",
            b"_NET_WM_STATE_DEMANDS_ATTENTION",
            b"_NET_ACTIVE_WINDOW",
            b"_NET_FRAME_EXTENTS",
            b"_NET_SUPPORTED",
            b"_NET_SUPPORTING_WM_CHECK",
            b"_NET_WM_WINDOW_TYPE",
            b"_NET_WM_WINDOW_TYPE_NORMAL",
            b"_NET_WM_WINDOW_TYPE_POPUP_MENU",
            b"_MOTIF_WM_HINTS",
            b"_GTK_APPLICATION_ID",
            b"_NET_WM_MOVERESIZE",
            b"MANAGER",
            b"_NET_WM_PING",
            b"_NET_WM_SYNC_REQUEST",
            b"_NET_WM_SYNC_REQUEST_COUNTER",
        ];
        let failed = |error: &dyn std::fmt::Display| crate::PlatformError::Init {
            message: format!("cannot intern the X11 window atoms: {error}"),
        };
        let xcb = connection.xcb();
        let cookies = NAMES
            .iter()
            .map(|name| xcb.intern_atom(false, name))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| failed(&error))?;
        let selection_name = format!("WM_S{}", connection.screen_number());
        let selection = xcb
            .intern_atom(false, selection_name.as_bytes())
            .map_err(|error| failed(&error))?;
        let compositing_name = format!("_NET_WM_CM_S{}", connection.screen_number());
        let compositing = xcb
            .intern_atom(false, compositing_name.as_bytes())
            .map_err(|error| failed(&error))?;
        let mut atoms = [0; NAMES.len()];
        for (atom, cookie) in atoms.iter_mut().zip(cookies) {
            *atom = cookie.reply().map_err(|error| failed(&error))?.atom;
        }
        let wm_selection = selection.reply().map_err(|error| failed(&error))?.atom;
        let cm_selection = compositing.reply().map_err(|error| failed(&error))?.atom;
        let [
            wm_protocols,
            wm_delete_window,
            wm_state,
            wm_change_state,
            net_wm_name,
            net_wm_icon,
            utf8_string,
            net_wm_pid,
            net_wm_state,
            hidden,
            maximized_horz,
            maximized_vert,
            fullscreen,
            above,
            below,
            demands_attention,
            net_active_window,
            net_frame_extents,
            net_supported,
            net_supporting_wm_check,
            net_wm_window_type,
            net_wm_window_type_normal,
            net_wm_window_type_popup_menu,
            motif_wm_hints,
            gtk_application_id,
            net_wm_moveresize,
            manager,
            net_wm_ping,
            net_wm_sync_request,
            net_wm_sync_request_counter,
        ] = atoms;
        Ok(Self {
            wm_protocols,
            wm_delete_window,
            wm_state,
            wm_change_state,
            net_wm_name,
            net_wm_icon,
            utf8_string,
            net_wm_pid,
            net_wm_state,
            states: NetWmStateAtoms {
                hidden,
                maximized_horz,
                maximized_vert,
                fullscreen,
            },
            levels: LevelAtoms { above, below },
            demands_attention,
            net_active_window,
            net_frame_extents,
            net_supported,
            net_supporting_wm_check,
            net_wm_window_type,
            net_wm_window_type_normal,
            net_wm_window_type_popup_menu,
            motif_wm_hints,
            gtk_application_id,
            net_wm_moveresize,
            wm_selection,
            cm_selection,
            manager,
            net_wm_ping,
            net_wm_sync_request,
            net_wm_sync_request_counter,
        })
    }

    /// The `_NET_SUPPORTED` atoms the window's capabilities read.
    fn support(&self) -> SupportAtoms {
        SupportAtoms {
            maximized_horz: self.states.maximized_horz,
            maximized_vert: self.states.maximized_vert,
            fullscreen: self.states.fullscreen,
            moveresize: self.net_wm_moveresize,
            above: self.levels.above,
            below: self.levels.below,
        }
    }

    /// Whether a change of property `atom` on a window can change its
    /// snapshot.
    fn concerns_window(&self, atom: xproto::Atom) -> bool {
        atom == self.net_wm_state || atom == self.wm_state || atom == self.net_frame_extents
    }

    /// Whether a change of property `atom` on the root window can change what
    /// the window manager supports.
    fn concerns_support(&self, atom: xproto::Atom) -> bool {
        atom == self.net_supported || atom == self.net_supporting_wm_check
    }
}

/// What a press on a window's chrome is answered from (ADR-0286 §10).
#[derive(Debug, Default)]
struct Chrome {
    /// The regions of the last composited frame, in device pixels.
    projected: ProjectedInputRegions,
    /// The last press on the bar, and one armed to move the window.
    presses: ChromePresses,
    /// The button of the press the window took, whose release it takes too.
    held: Option<u32>,
}

/// The `_NET_WM_MOVERESIZE` direction that moves a window.
const MOVERESIZE_MOVE: u32 = 8;

/// The `_NET_WM_MOVERESIZE` direction that resizes a window from `edge`, `None`
/// for an edge it names none for.
const fn moveresize_direction(edge: ResizeEdge) -> Option<u32> {
    Some(match edge {
        ResizeEdge::TopLeft => 0,
        ResizeEdge::Top => 1,
        ResizeEdge::TopRight => 2,
        ResizeEdge::Right => 3,
        ResizeEdge::BottomRight => 4,
        ResizeEdge::Bottom => 5,
        ResizeEdge::BottomLeft => 6,
        ResizeEdge::Left => 7,
        _ => return None,
    })
}

/// An XInput 2 fixed-point coordinate.
fn fp1616(value: i32) -> f64 {
    f64::from(value) / 65536.0
}

/// The size a window the user cannot resize is held at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixedSize {
    /// This content size, in device pixels.
    At(Size<i32>),
    /// The one the window has once it is back in normal mode: it was fixed in
    /// another mode, or on its way between two, where only the window manager
    /// knows that size.
    AsItReturns,
}

/// What a window keeps of what it was asked, which the server does not hold
/// in a form it reads back.
#[derive(Debug)]
struct Record {
    title: String,
    constraints: SizeConstraints,
    /// The size the window is held at, where the
    /// user cannot resize it.
    fixed: Option<FixedSize>,
    /// The limits in `WM_NORMAL_HINTS` leave the window free to cover the
    /// screen: a window manager keeps a window of a fixed size out of a mode
    /// that has another, and in one it was fixed in.
    limits_lifted: bool,
    /// What the window is mapped with, while it is not mapped.
    to_map: ToMap,
    /// The level asked of the window manager, until its state changes.
    level_asked: Option<WindowLevel>,
    /// The frame the window was last asked for: the window manager's
    /// decorations are on for the system's alone.
    frame: WindowFrame,
    /// The application wants the window shown: mapped, or waiting for its
    /// first frame to be.
    shown: bool,
    /// The window waits unmapped for its first frame.
    reveal_pending: bool,
    /// The window was asked to minimize while unmapped: it is, once mapped.
    minimize_on_map: bool,
    /// The server had the window and what it lies in on the screen at the last read.
    viewable: bool,
    /// The last visibility the server reported: fully covered.
    obscured: bool,
    /// The mode the server's properties said at the last read, which a
    /// command acts on: the snapshot keeps the mode the window left while the
    /// window manager answers a mode change in steps.
    mode: WindowMode,
    /// Where the window returns to from another mode.
    normal: NormalPlace,
    /// The content size last published, which a frame follows the change of.
    content: Option<Size<i32>>,
    /// The focus the accessibility bridge was last told of.
    focus_told: bool,
    /// Where the window was on the screen at the last read of the server.
    bounds: Option<ScreenBounds>,
    /// Where the accessibility bridge was last told the window is.
    bounds_told: Option<ScreenBounds>,
    /// The window manager's support last read, kept for a window whose
    /// platform is gone.
    support: WindowManagerSupport,
    /// The scale of the display the window was last read on, or opened on.
    scale: DevicePixelRatio,
    /// The window's size hints are device pixels at a scale it has left:
    /// the next read writes them again at the new one.
    hints_rescaled: bool,
    /// The content size, in logical pixels, the window had in normal mode as
    /// the scale changed, which it takes at the new scale once it is in that
    /// mode.
    kept_through_rescale: Option<WindowExtent>,
    /// The steps the user's resize takes, in logical pixels
    /// (`WM_NORMAL_HINTS`).
    resize_increments: Option<WindowExtent>,
    /// The proportion the user's resize keeps (`WM_NORMAL_HINTS`).
    aspect_ratio: Option<AspectRatio>,
    /// The window asks for its user (`WM_HINTS`) until it has the focus.
    asks_attention: bool,
}

/// One X11 window of the platform's connection.
///
/// Lives on the owner thread (ADR-0254 §5): the thread that presents its
/// frames reaches it through its [`SurfaceTarget`](flui_platform::SurfaceTarget)
/// and another thread asks it for a frame through its redraw requester.
pub struct X11Window {
    id: WindowId,
    xid: xproto::Window,
    connection: Arc<X11Connection>,
    /// What a renderer presents the window on.
    driver: Arc<DriverConnection>,
    atoms: WindowAtoms,
    /// The platform's windows, which hold this one until it closes.
    windows: Weak<X11Windows>,
    delivery: Rc<WindowDelivery>,
    /// What the table's positions made for the window: its AT-SPI bridge, its
    /// text input, and the haptics and chrome X11 does not have.
    facets: WindowFacets,
    cell: Arc<WindowStateCell>,
    /// The frame asked for and not delivered yet.
    asked: Arc<FrameAsked>,
    /// An `Expose` came since the last frame delivered: the next frame's
    /// request says the window's content was lost.
    exposed: Cell<bool>,
    doorbell: Doorbell,
    displays: Arc<dyn HostDisplays>,
    /// The windows' input, which delivers this window's pointers and keys
    /// and shows its cursor.
    input: Rc<dyn LoopInput>,
    /// The windows' drag and drop, which offers this window the drags over
    /// it.
    drag: Rc<dyn LoopDrag>,
    /// The windows' text input, which serves this window's field to the
    /// input method and hands it the window's keys.
    text: Rc<dyn LoopText>,
    /// The scale the input reads this window's positions at.
    input_scale: WindowScale,
    record: RefCell<Record>,
    /// The chrome regions a press is answered from, and the window's presses
    /// on them (ADR-0286 §10).
    chrome: RefCell<Chrome>,
    /// The counters a synchronised resize waits on, where the server has the
    /// SYNC extension.
    counters: Option<SyncCounters>,
    /// The presents the renderer makes, and what the server says of them.
    presents: PresentEvents,
    /// The server has the window mapped, as of the last event read: a present it
    /// takes while it has not puts nothing on the screen.
    mapped: Cell<bool>,
    /// When those counters are set; never borrowed across code the window
    /// does not own.
    resize_sync: RefCell<ResizeSync>,
    /// How long the window's frame waits for room in the renderer's swap chain.
    room_wait: RefCell<RoomWait>,
    /// An event said the window may differ from its snapshot, and the loop
    /// has not had it read itself since.
    unread: Cell<bool>,
    /// A revision was published with nobody told: a command read the window
    /// it was half way through changing, where no handler may run. The next
    /// read that may announce tells the handler.
    unannounced: Cell<bool>,
    /// What keeps the window's screen on; `None` in it where the platform is
    /// gone.
    screen_on: ScreenOn<Option<LitScreen>>,
    /// The menus of the window on X windows of their own.
    popups: Popups,
    closed: Cell<bool>,
    /// Where the X window is in its end.
    native: Cell<NativeWindow>,
}

/// Where an X window is in its end. Letting go of the handler is owed in
/// every state but [`Released`](Self::Released): a window the server destroyed
/// still holds a handler, and a renderer whose surface names a window that is
/// gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeWindow {
    /// On the server, and the handler held.
    Live,
    /// Destroyed by another client (`DestroyNotify`); the handler still held.
    DestroyedByServer,
    /// The handler's release is scheduled (`WindowDelivery::clear_then`),
    /// and with it the X window's destruction where the server still has it.
    Released,
}

impl std::fmt::Debug for X11Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Window")
            .field("id", &self.id)
            .field("xid", &self.xid)
            .field("closed", &self.closed.get())
            .finish_non_exhaustive()
    }
}

impl X11Window {
    fn xcb(&self) -> &x11rb::xcb_ffi::XCBConnection {
        self.connection.xcb()
    }

    /// The window manager's support, read by the platform, or the last read
    /// once the platform is gone, and whether the driver's presents name this
    /// window's frames.
    fn support(&self) -> WindowManagerSupport {
        let support = match self.windows.upgrade() {
            Some(windows) => windows.support(),
            None => self.record.borrow().support,
        };
        support.with_presents(support.names_presents && self.presents.may_name_frames())
    }

    /// The colour scheme the system applies, as the platform last heard it.
    fn appearance(&self) -> Brightness {
        self.windows
            .upgrade()
            .map_or(Brightness::Light, |windows| windows.appearance.get())
    }

    /// Whether the machine saves energy, as the platform last heard it.
    fn saves_energy(&self) -> bool {
        (self.windows.upgrade()).is_some_and(|windows| windows.saves_energy.get())
    }

    /// How long the desktop lets a double click take, as the platform last
    /// heard it.
    pub(crate) fn double_click(&self) -> Duration {
        (self.windows.upgrade()).map_or(DOUBLE_CLICK_INTERVAL, |windows| windows.double_click.get())
    }

    /// The display snapshot, or none when it cannot be read.
    fn display_snapshot(&self) -> Option<DisplaySnapshot> {
        self.displays.snapshot().ok()
    }

    /// The focus the window last told its accessibility bridge of.
    #[cfg(test)]
    pub(crate) fn told_focus(&self) -> bool {
        self.record.borrow().focus_told
    }

    /// What the window's state publisher does (a hover the input reports):
    /// the window is marked like for any event of the server's, and the
    /// loop's read this turn publishes and announces the revision. A pointer
    /// crossing the window's edge costs no read of its own.
    fn publish_at_the_turns_read(&self) -> Publication {
        self.mark_stale();
        Publication::Held
    }

    /// Read the window from the server if an event marked it since its last
    /// snapshot, so a command acts on the window as it is now. A command
    /// that went by the last snapshot would act on what the window was a
    /// turn ago (leave an iconic window unmapped, say, or ask a window
    /// manager that is gone for a mode).
    ///
    /// Nobody is told of a revision this read publishes: the command is half
    /// way through, with its own state not committed yet, and a handler that
    /// ran here could command the window again under it. The revision is
    /// announced by the next read that may ([`PlatformWindow::state`]): the
    /// command's own at its end, or the next turn's, which the read asks for
    /// so that a command that ends early (refused, failed, unwound) leaves
    /// nobody waiting for something else to wake the loop.
    fn read_if_stale(&self) -> PublishedState {
        let published_state = self.cell.read_unannounced(&self.delivery, || self.sample());
        if published_state.changed {
            self.unannounced.set(true);
            self.owe_a_read();
            // Nothing is reported here, where a `tracing` subscriber would
            // run inside the command: a ring fails only with the loop's own
            // descriptor, and then no turn is left to announce anything.
            let _: Result<(), crate::PlatformError> = self.doorbell.ring();
        }
        published_state
    }

    /// The snapshot a command is opened against: the one
    /// [`read_if_stale`](Self::read_if_stale) leaves published.
    fn state_now(&self) -> WindowState {
        self.read_if_stale().state
    }

    /// The mode a command acts on: the one the server's properties say,
    /// read again if an event marked the window
    /// ([`read_if_stale`](Self::read_if_stale)). It is the record's and not
    /// the snapshot's, which keeps the mode the window left while the window
    /// manager answers a mode change in steps.
    fn mode_now(&self) -> WindowMode {
        self.read_if_stale();
        self.record.borrow().mode
    }

    /// The loop has the window follow its state at the turn's read.
    fn owe_a_read(&self) {
        self.unread.set(true);
        if let Some(windows) = self.windows.upgrade() {
            windows.unread.set(true);
        }
    }

    /// An event of the server's says the window may differ from its last
    /// snapshot: the next read of its state asks the server, and the loop
    /// has the window follow it once this turn
    /// (`LoopWindows::read_stale`). No request is made here, so what a
    /// stream of events costs does not grow with it.
    fn mark_stale(&self) {
        self.cell.invalidate();
        self.owe_a_read();
    }

    /// The window differs from its last snapshot by something it just did
    /// itself (a command, its opening, its reveal): read it again now and
    /// follow what it reads.
    fn refresh_state(&self) {
        self.cell.invalidate();
        self.follow_state();
    }

    /// Follow the window's state: raise `state_changed` for a new revision,
    /// or for one a command published with nobody told, from the host's own
    /// turn; tell the bridge of a change of focus or of where the window is
    /// on the screen, and ask for a frame when the content changed size. The
    /// server is asked only if the snapshot is stale.
    fn follow_state(&self) {
        self.unread.set(false);
        let published_state = self.cell.read_unannounced(&self.delivery, || self.sample());
        let unannounced = self.unannounced.take();
        let state = published_state.state;
        // The window's own record and what follows from it come first, and
        // the handler, code the host does not own, last: a command the
        // handler applies follows the window again inside it, and must find
        // this read already committed, not have its newer focus put back by
        // this one afterwards.
        let (focus_changed, new_bounds, resized, rescaled, seen) = {
            let mut record = self.record.borrow_mut();
            let focus_changed = std::mem::replace(&mut record.focus_told, state.focus.is_focused())
                != state.focus.is_focused();
            let bounds = record.bounds;
            let new_bounds =
                bounds.filter(|_| std::mem::replace(&mut record.bounds_told, bounds) != bounds);
            // A change of a size known before: the first one an `Expose`
            // paints.
            let content = state.metrics.map(WindowMetrics::physical);
            let resized =
                record.content.is_some() && content.is_some() && record.content != content;
            if content.is_some() {
                record.content = content;
            }
            (
                focus_changed,
                new_bounds,
                resized,
                std::mem::take(&mut record.hints_rescaled),
                record.asks_attention && state.focus.is_focused(),
            )
        };
        // The limits, the steps and the proportion are device pixels.
        if rescaled && !self.closed.get() {
            self.write_size_hints(None);
            if let Err(error) = self.xcb().flush() {
                tracing::debug!(%error, "cannot set an X11 window's size hints");
            }
        }
        if !self.closed.get() {
            self.keep_the_size_through_a_rescale();
        }
        if !self.closed.get() {
            self.hold_the_size_of_the_mode();
        }
        // The window manager takes back its own mark, and the client its hint
        // (ICCCM §4.1.2.4).
        if seen && !self.closed.get() {
            self.end_attention();
            if let Err(error) = self.xcb().flush() {
                tracing::debug!(%error, "cannot take back an X11 window's request for attention");
            }
        }
        if focus_changed {
            self.facets
                .accessibility
                .focus_changed(state.focus.is_focused());
        }
        if let Some(bounds) = new_bounds {
            self.facets.accessibility.bounds_changed(bounds);
        }
        if resized {
            self.request_redraw();
        }
        self.resize_read(self.asked.since().is_some());
        if published_state.changed || unannounced {
            self.delivery.dispatch_state_changed();
        }
    }

    /// The window manager asks, in a `WM_PROTOCOLS` message, for what the
    /// window takes: its close, an answer to its ping, or a synchronised
    /// resize.
    fn protocol_message(self: &Rc<Self>, message: &ClientMessageEvent) {
        if message.format != 32 {
            return;
        }
        let data = message.data.as_data32();
        let protocol = data[0];
        if protocol == self.atoms.wm_delete_window {
            self.close_requested();
        } else if protocol == self.atoms.net_wm_ping {
            // EWMH: the message goes back to the root with nothing changed
            // but its window. Answered here on the owner thread, so a window
            // whose owner hangs answers nothing and its window manager can
            // offer to end it; and sent now, not behind the turn's
            // application work and frames.
            self.send_to_root(ClientMessageEvent::new(
                32,
                self.connection.root(),
                message.type_,
                data,
            ));
            if let Err(error) = self.xcb().flush() {
                tracing::debug!(%error, "cannot send an X11 window's answer to a ping");
            }
        } else if protocol == self.atoms.net_wm_sync_request
            && self.counters.is_some()
            && let Some(request) = SyncRequest::from_message(data)
        {
            self.resize_sync.borrow_mut().request(request);
        }
    }

    /// The window as the server and the window manager hold it now; a
    /// rectangle that describes no window costs the sample its geometry and
    /// nothing else.
    fn sample(&self) -> Sample {
        let read = self.read_server();
        let support = self.support();
        let capabilities = capabilities(support);
        let snapshot = self.display_snapshot();
        let mut record = self.record.borrow_mut();
        let Some(read) = read else {
            // The window is gone from the server, or the connection failed:
            // what it last published stands, short of what it was asked.
            let mut state = self.cell.published();
            state.visible = false;
            state.focus = flui_platform::WindowFocus::Inactive;
            return Sample::from(state);
        };
        // What a window manager wrote on the window stands while one runs.
        let frame = support.kept(read.frame);
        // A window not mapped is in the mode it is mapped in: what a window
        // manager wrote there it takes back as it lets go of the window.
        let unmapped = record.reveal_pending || !record.shown || record.to_map.is_on_its_way();
        let (wm_state, net_state, level) = if unmapped {
            let state = &record.to_map.state;
            (
                None,
                NetWmState::from_atoms(state, &self.atoms.states),
                level_of(state, &self.atoms.levels),
            )
        } else {
            (read.wm_state, read.net_state, read.level)
        };
        let mode = mode_of(support.kept(mode_flags(wm_state, net_state)));
        record.mode = mode;
        record.viewable = read.map_state == MapState::VIEWABLE;
        let settled = self.settles_in(mode, Instant::now());
        let level = support.kept(level);
        let cursor_grab = self.input.pointer_grab(self.window_ref());
        let outer = outer_bounds(read.origin, read.content, frame);
        // The frame extents are not negative, so the content lies within
        // the outer rectangle unless that saturated; such a read is not told.
        if let Ok(bounds) = ScreenBounds::try_new(outer, Bounds::new(read.origin, read.content)) {
            record.bounds = Some(bounds);
        }
        // The display the window is on: the output it overlaps most, else the
        // nearest; its position is measured there.
        let display = snapshot
            .as_ref()
            .and_then(|snapshot| display_of(snapshot, outer));
        let scale = window_scale(display, record.scale);
        if record.scale != scale {
            record.hints_rescaled = true;
            if let Some(normal) = record.normal.geometry() {
                let kept = record.kept_through_rescale;
                record.kept_through_rescale = kept.or(Some(normal.content_size()));
                // Its corner stays where it is on the desktop, and a point of
                // a display is counted in pixels of the display's scale.
                let ratio = record.scale.get() / scale.get();
                let at = normal.position().and_then(|position| {
                    let at = position.at();
                    let at = Point::new(at.x * ratio, at.y * ratio);
                    flui_platform::WindowPosition::try_new(position.display(), at).ok()
                });
                record.normal.ask(|normal| normal.at(at));
            }
        }
        record.scale = scale;
        self.input_scale.set(scale);
        // Remembered for a window whose platform is gone.
        record.support = support;
        // Shown while mapped, waiting for its first frame to be, or iconic: a
        // window manager unmaps the windows it iconifies (ICCCM 4.1.4). One
        // the application hid is withdrawn, iconic or not, and stays hidden
        // while the window manager still says iconic of it.
        let visible = record.reveal_pending
            || read.map_state != MapState::UNMAPPED
            || (record.shown && mode == WindowMode::Minimized);
        // Mapped under an unmapped ancestor (a window manager's frame on
        // another workspace) or fully covered.
        let occluded = read.map_state == MapState::UNVIEWABLE || record.obscured;
        let geometry = logical_geometry(outer, display, scale).and_then(|geometry| {
            let content = flui_platform::WindowExtent::try_new(Size::new(
                scale.to_logical(f64::from(read.content.width)),
                scale.to_logical(f64::from(read.content.height)),
            ))?;
            let normal = match mode {
                WindowMode::Normal => {
                    // A hidden window has no frame, and may not lie where it is
                    // mapped again. One whose scale changed has the size of the
                    // old scale still.
                    let known = record.normal.geometry().is_some();
                    let old = unmapped || record.kept_through_rescale.is_some();
                    if settled && !(old && known) {
                        record.normal.read(NormalGeometry::new(geometry, content));
                    }
                    None
                }
                _ => record.normal.geometry(),
            };
            Ok(SampledGeometry {
                outer: geometry,
                content,
                normal,
            })
        });
        if mode == WindowMode::Normal
            && support.extended()
            && record.frame.has_system_title_bar()
            && let Some(windows) = self.windows.upgrade()
        {
            windows.frame_inset.record(frame.added());
        }
        let metrics = WindowMetrics::try_new(read.content, scale).ok();
        let popup_area =
            crate::window::work_areas::popup_area(snapshot.as_ref(), read.origin, scale);
        Sample::read(geometry, |state| {
            let state = state
                .with_mode(mode)
                .with_visible(visible)
                .with_title(Some(record.title.clone()))
                .with_constraints(record.constraints)
                .with_resizable(record.fixed.is_none())
                .with_frame(record.frame)
                .with_display(display.map(DisplayFrame::display))
                .with_popup_area(popup_area);
            ReportedFacts {
                metrics,
                brightness: self.appearance(),
                insets: flui_platform::WindowInsets::ZERO,
                execution: flui_platform::WindowExecutionState::Running,
                occluded,
                hovered: self.delivery.hovered(),
                // The window manager names the active window after the focus
                // moved, so the two can disagree for a read: the focus wins.
                focus: flui_platform::WindowFocus::reported(
                    read.focused,
                    if support.extended() {
                        read.active
                    } else {
                        read.focused
                    },
                ),
                capabilities,
                // A move or resize the window manager runs for the user is
                // not read yet (docs/gaps.md).
                interaction: flui_platform::WindowInteraction::Unknown,
                cursor_grab,
                level,
                // No material: the server draws nothing behind the content.
                backdrop: false,
            }
            .onto(state)
        })
    }

    /// Ask the server for what the snapshot reads, every request first, then
    /// every reply. `None` when the window is gone or the connection failed.
    fn read_server(&self) -> Option<ServerRead> {
        let xcb = self.xcb();
        let root = self.connection.root();
        let atoms = &self.atoms;
        let geometry = xcb.get_geometry(self.xid).ok()?;
        let origin = xcb.translate_coordinates(self.xid, root, 0, 0).ok()?;
        let attributes = xcb.get_window_attributes(self.xid).ok()?;
        let net_state = xcb
            .get_property(
                false,
                self.xid,
                atoms.net_wm_state,
                AtomEnum::ATOM,
                0,
                PROPERTY_READ_LENGTH,
            )
            .ok()?;
        let wm_state = xcb
            .get_property(false, self.xid, atoms.wm_state, atoms.wm_state, 0, 2)
            .ok()?;
        let frame = xcb
            .get_property(
                false,
                self.xid,
                atoms.net_frame_extents,
                AtomEnum::CARDINAL,
                0,
                4,
            )
            .ok()?;
        let focus = xcb.get_input_focus().ok()?;
        let active = xcb
            .get_property(false, root, atoms.net_active_window, AtomEnum::WINDOW, 0, 1)
            .ok()?;

        let geometry = geometry.reply().ok()?;
        let origin = origin.reply().ok()?;
        let attributes = attributes.reply().ok()?;
        let words = |reply: xproto::GetPropertyReply| -> Vec<u32> {
            reply.value32().map_or_default(Iterator::collect)
        };
        let net_state = words(net_state.reply().ok()?);
        let wm_state = words(wm_state.reply().ok()?);
        let frame = words(frame.reply().ok()?);
        let focus = focus.reply().ok()?.focus;
        let active = words(active.reply().ok()?);
        Some(ServerRead {
            origin: Point::new(i32::from(origin.dst_x), i32::from(origin.dst_y)),
            content: Size::new(i32::from(geometry.width), i32::from(geometry.height)),
            frame: FrameExtents::from_property(&frame).unwrap_or_default(),
            map_state: attributes.map_state,
            wm_state: WmState::from_property(&wm_state),
            net_state: NetWmState::from_atoms(&net_state, &atoms.states),
            level: level_of(&net_state, &atoms.levels),
            focused: focus == self.xid,
            active: active.first() == Some(&self.xid),
        })
    }

    /// The scale of the display the window was last read on: the primary's
    /// when it is on none, the one it opened on before it was read.
    fn scale(&self) -> DevicePixelRatio {
        self.record.borrow().scale
    }

    /// Ask the window manager to add or remove up to two `_NET_WM_STATE`
    /// states of the window, which it manages (EWMH).
    fn send_state(&self, action: StateAction, first: xproto::Atom, second: xproto::Atom) {
        self.send_to_root(ClientMessageEvent::new(
            32,
            self.xid,
            self.atoms.net_wm_state,
            [action as u32, first, second, SOURCE_APPLICATION, 0],
        ));
    }

    /// Send `message` about the window to the root window, where the window
    /// manager hears it.
    fn send_to_root(&self, message: impl Into<[u8; 32]>) {
        let sent = self.xcb().send_event(
            false,
            self.connection.root(),
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            message,
        );
        if let Err(error) = sent {
            tracing::debug!(%error, "cannot send an X11 window's request to the window manager");
        }
    }

    /// An XInput 2 pointer event over the window's chrome: whether the window
    /// took it from the input (ADR-0286 §10). A primary press on a move region
    /// arms a move the window manager starts once the pointer travels, a
    /// second one soon after toggles maximize, a press on the resize band or a
    /// resize region hands the window manager a resize; the release of a taken
    /// press is taken too. The window manager is asked with nothing borrowed.
    fn chrome_event(&self, event: &Event) -> bool {
        match event {
            Event::XinputButtonPress(press) => self.chrome_press(press),
            Event::XinputMotion(motion) => {
                self.chrome_motion(motion);
                false
            }
            Event::XinputButtonRelease(release) => {
                let mut chrome = self.chrome.borrow_mut();
                if chrome.held != Some(release.detail) {
                    return false;
                }
                chrome.held = None;
                chrome.presses.released();
                true
            }
            _ => false,
        }
    }

    fn chrome_press(&self, press: &x11rb::protocol::xinput::ButtonPressEvent) -> bool {
        use x11rb::protocol::xinput::PointerEventFlags;

        if self.closed.get() {
            return false;
        }
        let emulated = u32::from(press.flags) & u32::from(PointerEventFlags::POINTER_EMULATED) != 0;
        let button = match press.detail {
            1 => PressButton::Primary,
            3 => PressButton::Secondary,
            _ => return false,
        };
        // A touch's emulated pointer is the application's: touches reach it as
        // their own.
        if emulated {
            return false;
        }
        let Some(point) = device_point(fp1616(press.event_x), fp1616(press.event_y)) else {
            return false;
        };
        let (frame, scale, content, resizable) = {
            let record = self.record.borrow();
            (
                record.frame,
                record.scale,
                record.content,
                record.fixed.is_none(),
            )
        };
        let titled = match frame {
            WindowFrame::AppTitleBar(_) => true,
            // One with no frame draws its own resize areas, and one with the
            // window manager's has its title bar there.
            WindowFrame::None => false,
            _ => return false,
        };
        // One read for the whole press: its resize band and its toggle go by
        // the same mode, the window's now.
        let mode = self.mode_now();
        let band = titled
            .then(|| {
                let resizes = resizable && mode == WindowMode::Normal;
                content.and_then(|size| ResizeBand::of(size, scale.get(), resizes))
            })
            .flatten();
        let double_click = DoubleClick {
            scale: scale.get(),
            within: self.double_click(),
        };
        let answer = {
            let mut chrome = self.chrome.borrow_mut();
            chrome.held = None;
            let Chrome {
                projected, presses, ..
            } = &mut *chrome;
            presses.press(
                projected.sent(),
                point,
                button,
                band,
                Instant::now(),
                double_click,
            )
        };
        match answer {
            // The window manager's menu is asked for with a message only some
            // window managers take (`_GTK_SHOW_WINDOW_MENU`); the press stays
            // the application's.
            ChromePress::App | ChromePress::WindowMenu => return false,
            _ if self.input.dismiss_menu() => {
                self.chrome.borrow_mut().presses.released();
                return true;
            }
            ChromePress::Move => {}
            ChromePress::Resize(edge) => {
                let Some(direction) = moveresize_direction(edge) else {
                    return false;
                };
                self.move_resize(direction, press);
                return true;
            }
            ChromePress::ToggleMaximize => {
                let mode = match mode {
                    WindowMode::Maximized => WindowMode::Normal,
                    _ => WindowMode::Maximized,
                };
                if let Err(error) = self.enter_mode(mode) {
                    tracing::debug!(%error, "cannot toggle an X11 window's maximize");
                }
                if let Err(error) = self.xcb().flush() {
                    tracing::debug!(%error, "cannot toggle an X11 window's maximize");
                }
                self.mark_stale();
            }
        }
        self.chrome.borrow_mut().held = Some(press.detail);
        true
    }

    /// The pointer moved with a taken press on the bar held: the window manager
    /// moves the window once it has travelled far enough.
    fn chrome_motion(&self, motion: &x11rb::protocol::xinput::ButtonPressEvent) {
        let Some(point) = device_point(fp1616(motion.event_x), fp1616(motion.event_y)) else {
            return;
        };
        let scale = self.record.borrow().scale;
        let starts = {
            let mut chrome = self.chrome.borrow_mut();
            chrome.held == Some(1) && chrome.presses.moved(point, scale.get())
        };
        if starts {
            // The window manager takes the pointer, and with it the release.
            self.chrome.borrow_mut().held = None;
            self.move_resize(MOVERESIZE_MOVE, motion);
        }
    }

    /// Hand the window manager a move or a resize in `direction`, from the
    /// pointer where `event` saw it: the pointer's grab is let go of first,
    /// so the window manager can take it.
    fn move_resize(&self, direction: u32, event: &x11rb::protocol::xinput::ButtonPressEvent) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a root coordinate of the X server fits the i16 range it came from"
        )]
        let root = |value: i32| fp1616(value).round() as i32;
        // A hold of the pointer the window asked for ends with the grab.
        self.input.let_pointer_go(self.window_ref());
        if let Err(error) = self.xcb().ungrab_pointer(x11rb::CURRENT_TIME) {
            tracing::debug!(%error, "cannot let go of the pointer for the window manager");
        }
        self.send_to_root(ClientMessageEvent::new(
            32,
            self.xid,
            self.atoms.net_wm_moveresize,
            [
                root(event.root_x).cast_unsigned(),
                root(event.root_y).cast_unsigned(),
                direction,
                event.detail,
                // A request of an application.
                1,
            ],
        ));
        if let Err(error) = self.xcb().flush() {
            tracing::debug!(%error, "cannot ask the window manager to move the window");
        }
    }

    /// Whether the window is unmapped and waits to be shown: the window
    /// manager does not manage it, and reads a mode from its properties when
    /// it maps it.
    fn unmapped(&self) -> bool {
        let record = self.record.borrow();
        record.reveal_pending || !record.shown
    }

    /// Whether the window is open and the application wants it shown,
    /// mapped or waiting for its first frame to be.
    fn shown(&self) -> bool {
        !self.closed.get() && self.record.borrow().shown
    }

    /// Enter `mode`. Leaving fullscreen first keeps entering a mode from
    /// depending on what the window manager makes of two states at once.
    fn enter_mode(&self, mode: WindowMode) -> Result<(), ApplyError> {
        if !matches!(
            mode,
            WindowMode::Normal
                | WindowMode::Minimized
                | WindowMode::Maximized
                | WindowMode::Fullscreen
        ) {
            return Err(not_carried_out(&WindowCommand::SetMode(mode)));
        }
        if self.unmapped() {
            self.record.borrow_mut().minimize_on_map = mode == WindowMode::Minimized;
            self.end_mode_wait();
            self.map_in_mode(mode);
            return Ok(());
        }
        let states = self.atoms.states;
        let current = self.mode_now();
        self.expect_mode(mode);
        self.hold_the_size_of_the_mode();
        self.set_pending_mode(mode);
        let minimized = current == WindowMode::Minimized;
        match mode {
            WindowMode::Minimized => self.send_to_root(ClientMessageEvent::new(
                32,
                self.xid,
                self.atoms.wm_change_state,
                [ICONIC_STATE, 0, 0, 0, 0],
            )),
            WindowMode::Maximized => {
                self.send_state(StateAction::Remove, states.fullscreen, 0);
                if minimized {
                    self.restore();
                }
                self.send_state(
                    StateAction::Add,
                    states.maximized_horz,
                    states.maximized_vert,
                );
            }
            WindowMode::Fullscreen => {
                if minimized {
                    self.restore();
                }
                self.send_state(StateAction::Add, states.fullscreen, 0);
            }
            _ => {
                self.send_state(StateAction::Remove, states.fullscreen, 0);
                self.send_state(
                    StateAction::Remove,
                    states.maximized_horz,
                    states.maximized_vert,
                );
                // It comes back in the mode the lines above left it.
                if minimized {
                    self.restore();
                }
            }
        }
        Ok(())
    }

    /// Bring the minimized window back: mapped, as ICCCM 4.1.4 has an iconic
    /// window return, and activated where the window manager takes that. One
    /// that composites keeps an iconic window mapped (Mutter), so the server
    /// sends it no `MapRequest` to hear.
    fn restore(&self) {
        let brought_forward = self.map();
        if !brought_forward && self.support().extended() {
            self.activate();
        }
    }

    /// Map the window, and minimize it after when that is what it was last asked
    /// to be. Returns whether a launch forwarded while no window was shown
    /// brought it forward, at that launch's time.
    fn map(&self) -> bool {
        if let Err(error) = self.xcb().map_window(self.xid) {
            tracing::debug!(%error, "cannot map an X11 window");
        }
        let minimize = std::mem::take(&mut self.record.borrow_mut().minimize_on_map);
        if minimize {
            self.expect_mode(WindowMode::Minimized);
            self.send_to_root(ClientMessageEvent::new(
                32,
                self.xid,
                self.atoms.wm_change_state,
                [ICONIC_STATE, 0, 0, 0, 0],
            ));
            return false;
        }
        let forwarded = self
            .windows
            .upgrade()
            .and_then(|windows| windows.forwarded_activation.take());
        forwarded.inspect(|time| self.activate_at(*time)).is_some()
    }

    /// Show the window: mapped, out of the minimized mode, and focused. A
    /// window that was unmapped starts uncovered; X reports the new mapping's
    /// visibility.
    fn show(&self) {
        let was_unmapped = {
            let mut record = self.record.borrow_mut();
            let was_unmapped = record.reveal_pending || !record.shown;
            record.reveal_pending = false;
            record.shown = true;
            if was_unmapped {
                record.obscured = false;
            }
            was_unmapped
        };
        if was_unmapped {
            self.before_it_is_mapped();
        }
        let brought_forward =
            (was_unmapped || self.mode_now() == WindowMode::Minimized) && self.map();
        if !brought_forward {
            self.activate();
        }
    }

    /// Withdraw the window (ICCCM 4.1.4): unmapped, with the synthetic
    /// `UnmapNotify` that tells the window manager to let go of it. A hidden
    /// window has no first frame to wait for.
    fn hide(&self) {
        self.end_attention();
        if !self.unmapped() {
            self.keep_what_it_is_mapped_with();
            // Nothing answers a window no window manager manages.
            self.end_mode_wait();
        }
        {
            let mut record = self.record.borrow_mut();
            record.reveal_pending = false;
            record.shown = false;
        }
        let mut failure = FirstPanic::new();
        self.take_popups(&mut failure);
        // A hidden window holds no pointer.
        self.input.let_pointer_go(self.window_ref());
        if let Err(error) = self.xcb().unmap_window(self.xid) {
            tracing::debug!(%error, "cannot unmap an X11 window");
        }
        self.send_to_root(UnmapNotifyEvent {
            response_type: xproto::UNMAP_NOTIFY_EVENT,
            sequence: 0,
            event: self.connection.root(),
            window: self.xid,
            from_configure: false,
        });
        failure.resume();
    }

    /// Give the window the focus: through the window manager where one speaks
    /// EWMH (`_NET_ACTIVE_WINDOW`, which also raises it), else from the server
    /// directly.
    fn activate(&self) {
        let chosen = (self.windows.upgrade()).and_then(|windows| windows.take_forward());
        self.activate_at(chosen.unwrap_or(x11rb::CURRENT_TIME));
    }

    /// [`activate`](Self::activate) at `time`, the server time of the user
    /// action that asked for it: a window manager that prevents focus
    /// stealing compares it with the user's last input.
    fn activate_at(&self, time: u32) {
        if self.support().extended() {
            self.send_to_root(ClientMessageEvent::new(
                32,
                self.xid,
                self.atoms.net_active_window,
                [SOURCE_APPLICATION, time, 0, 0, 0],
            ));
            return;
        }
        let raised = self.xcb().configure_window(
            self.xid,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        );
        let focused = self
            .xcb()
            .set_input_focus(InputFocus::PARENT, self.xid, time);
        if let Err(error) = raised.and(focused) {
            tracing::debug!(%error, "cannot focus an X11 window");
        }
    }

    /// Resize the content to `size`, in normal mode: a maximized or
    /// fullscreen window has no size of its own to set, so it returns to
    /// normal mode at the size asked for, as on every desktop host.
    fn resize(&self, size: Size<f64>) -> Result<(), ApplyError> {
        let scale = self.scale();
        let (Some(width), Some(height)) = (
            device_extent(size.width, scale),
            device_extent(size.height, scale),
        ) else {
            return Err(ApplyError::failed(format!(
                "{size:?} is not a size an X11 window takes"
            )));
        };
        // The mode the properties say, or one on its way to them.
        let modes = [
            Some(self.mode_now()),
            self.cell.mode_in_flight(Instant::now()),
        ];
        let covers = modes.contains(&Some(WindowMode::Maximized))
            || modes.contains(&Some(WindowMode::Fullscreen));
        if !self.unmapped() && covers {
            self.expect_mode(WindowMode::Normal);
            self.set_pending_mode(WindowMode::Normal);
            let states = self.atoms.states;
            self.send_state(StateAction::Remove, states.fullscreen, 0);
            self.send_state(
                StateAction::Remove,
                states.maximized_horz,
                states.maximized_vert,
            );
        }
        self.record.borrow_mut().kept_through_rescale = None;
        // Before the request, which a window manager holds between the limits
        // it reads.
        let fixed = self.record.borrow().fixed.is_some();
        if fixed {
            let size = Size::new(i32::from(width), i32::from(height));
            self.record.borrow_mut().fixed = Some(FixedSize::At(size));
            self.write_size_hints(None);
        }
        self.xcb()
            .configure_window(
                self.xid,
                &ConfigureWindowAux::new()
                    .width(u32::from(width))
                    .height(u32::from(height)),
            )
            .map_err(|error| ApplyError::failed(error.to_string()))?;
        let logical = |device: u16| scale.to_logical(f64::from(device));
        if let Ok(content) = WindowExtent::try_new(Size::new(logical(width), logical(height))) {
            let mut record = self.record.borrow_mut();
            record.normal.ask(|normal| resized(normal, content));
        }
        Ok(())
    }

    /// Move the window's outer top-left corner to `at`, a point of a display
    /// that converts through that display's own origin and scale. With the
    /// north-west gravity its hints give, the window manager places the frame
    /// there (ICCCM 4.1.2.3).
    ///
    /// # Errors
    /// [`ApplyError::DisplayGone`] for a display the snapshot no longer holds,
    /// [`PlatformFailure::OutOfRange`](flui_platform::PlatformFailure::OutOfRange)
    /// for a point past X11's 16-bit coordinates, both before any request.
    fn place(&self, at: WindowPosition) -> Result<(), ApplyError> {
        let frame = self
            .display_snapshot()
            .and_then(|snapshot| DisplayFrame::find(&snapshot, at.display()))
            .ok_or(ApplyError::DisplayGone(at.display()))?;
        let Some((x, y)) = x11_coordinates(frame, at.at()) else {
            return Err(ApplyError::Platform(
                flui_platform::PlatformFailure::OutOfRange,
            ));
        };
        self.xcb()
            .configure_window(
                self.xid,
                &ConfigureWindowAux::new().x(i32::from(x)).y(i32::from(y)),
            )
            .map_err(|error| ApplyError::failed(error.to_string()))?;
        // What a window manager does with a position asked of a window it holds
        // maximized or full screen is its own: the window may move and stay in
        // that mode, or stay where it is.
        let covering = |mode| matches!(mode, WindowMode::Maximized | WindowMode::Fullscreen);
        let mode = self
            .cell
            .mode_in_flight(Instant::now())
            .unwrap_or_else(|| self.mode_now());
        let on_its_way = self.record.borrow().to_map.is_on_its_way();
        if self.unmapped() || on_its_way || !covering(mode) {
            let mut record = self.record.borrow_mut();
            record.normal.ask(|normal| normal.at(Some(at)));
        }
        if self.unmapped() || on_its_way {
            self.record.borrow_mut().to_map.placed = true;
        }
        if self.unmapped() {
            self.write_the_state_to_map();
        }
        Ok(())
    }

    /// Ask for a frame, delivered on the loop's next turn.
    fn mark_redraw(&self) {
        if self.closed.get() {
            return;
        }
        self.asked.ask();
        if let Err(error) = self.doorbell.ring() {
            tracing::error!(%error, "a frame request could not wake the X11 loop");
        }
    }

    /// Close the window, once: withdrawn at once, `closed` delivered, out of
    /// the platform's table, and the X window destroyed after the handler is
    /// let go of. A [`WindowCommand::Close`] takes this path unasked, the
    /// window manager's close after the handler granted it.
    fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        {
            let mut record = self.record.borrow_mut();
            record.shown = false;
            record.reveal_pending = false;
        }
        // The steps below run user code (a tracing subscriber, `closed` and a
        // delivery queued ahead of it, the facets' detach). Every step runs
        // whichever one before it panics: `closed` is already set, so nothing
        // later releases what this close skips. The first panic resumes at
        // the end.
        let mut failure = FirstPanic::new();
        // Before the window they belong to.
        self.take_popups(&mut failure);
        // The visible effect does not wait for the handler.
        if self.native.get() == NativeWindow::Live
            && let Err(error) = self.xcb().unmap_window(self.xid)
        {
            failure.contain(|| tracing::debug!(%error, "cannot unmap a closing X11 window"));
        }
        failure.contain(|| self.delivery.dispatch_close());
        if let Some(windows) = self.windows.upgrade() {
            windows.forget(self.id);
        }
        failure.contain(|| self.facets.text.detach());
        failure.contain(|| self.facets.accessibility.detach());
        failure.contain(|| self.forget_features());
        failure.resume();
    }

    /// Tell the input, the drag and the text input the window is gone, then retire it. Each
    /// may run user code (a request's waker, a handler): the retirement runs
    /// whatever fails first, and the first failure goes on after it.
    fn forget_features(&self) {
        let mut failure = FirstPanic::new();
        self.take_popups(&mut failure);
        failure.contain(|| self.input.window_closed(self.window_ref()));
        failure.contain(|| self.drag.window_closed(self.window_ref()));
        failure.contain(|| self.text.window_closed(self.window_ref()));
        failure.contain(|| self.retire());
        failure.resume();
    }

    /// What a feature reaches this window by.
    fn window_ref(&self) -> WindowRef {
        WindowRef {
            xid: self.xid,
            id: self.id,
        }
    }

    /// Let go of the handler (`WindowDelivery::clear_then`), once, and destroy
    /// the X window after it, unless the server already has: the handler owns
    /// the renderer whose surface names the window, and a surface must not
    /// outlive its window. The retirement the release starts makes the
    /// surface target and the redraw requester answer for a window that is
    /// gone.
    ///
    /// A window whose surface target was asked, while it was open or before
    /// this release, to keep it past the close ([`X11Surface`]'s
    /// `keep_past_close`) is left unmapped instead, never destroyed: a raster
    /// thread that did not answer may still present over it. The platform's
    /// table no longer names it, so the events the server still sends for it
    /// reach no window.
    fn retire(&self) {
        let retirement = self.delivery.retirement();
        let live = match self.native.replace(NativeWindow::Released) {
            NativeWindow::Released => return,
            NativeWindow::Live => true,
            NativeWindow::DestroyedByServer => false,
        };
        self.screen_on.let_go();
        let connection = Arc::clone(&self.connection);
        let xid = self.xid;
        // The counters are this connection's, which the server keeps until it
        // closes: they go with the window, whoever destroyed it.
        let counters = self.counters;
        self.delivery.clear_then(move || {
            // A window the server destroyed has nothing left to destroy or
            // keep: a keep the release makes does nothing to it.
            let fate = retirement.settle();
            let xcb = connection.xcb();
            let ignored = x11rb::cookie::VoidCookie::ignore_error;
            let mut sent = Ok(());
            if let Some(counters) = counters {
                for counter in [counters.basic, counters.extended] {
                    sent = sent.and_then(|()| xcb.sync_destroy_counter(counter).map(ignored));
                }
            }
            if live {
                sent = sent.and_then(|()| match fate {
                    NativeFate::Destroy => xcb.destroy_window(xid).map(drop),
                    NativeFate::Keep => xcb.unmap_window(xid).map(drop),
                });
            }
            if let Err(error) = sent.and_then(|()| xcb.flush()) {
                tracing::debug!(%error, "cannot destroy or unmap a retired X11 window");
            }
        });
    }

    /// The window manager asks the window to close (`WM_DELETE_WINDOW`): the
    /// handler decides. A request raised while a handler method runs is
    /// answered later, and closes the window then if granted.
    fn close_requested(self: &Rc<Self>) {
        let window = Rc::downgrade(self);
        let decision = self.delivery.dispatch_close_request(move || {
            if let Some(window) = window.upgrade() {
                window.close();
            }
        });
        if decision == CloseDecision::Close {
            self.close();
        }
    }

    /// An event the server sent about this window.
    fn handle(self: &Rc<Self>, event: &Event) {
        match event {
            Event::Expose(expose) if expose.count == 0 => {
                self.exposed.set(true);
                self.mark_redraw();
            }
            Event::MapNotify(_) => {
                self.mapped.set(true);
                let minimize = std::mem::take(&mut self.record.borrow_mut().minimize_on_map);
                if minimize {
                    self.send_to_root(ClientMessageEvent::new(
                        32,
                        self.xid,
                        self.atoms.wm_change_state,
                        [ICONIC_STATE, 0, 0, 0, 0],
                    ));
                }
                if !self.unmapped() {
                    self.once_it_is_mapped();
                }
                self.mark_stale();
            }
            Event::VisibilityNotify(visibility) => {
                self.record.borrow_mut().obscured = visibility.state == Visibility::FULLY_OBSCURED;
                self.mark_stale();
            }
            Event::PropertyNotify(property) if self.atoms.concerns_window(property.atom) => {
                if property.atom == self.atoms.net_wm_state {
                    self.record.borrow_mut().level_asked = None;
                }
                self.mark_stale();
            }
            Event::ClientMessage(message) if message.type_ == self.atoms.wm_protocols => {
                self.protocol_message(message);
            }
            Event::DestroyNotify(_) => {
                // Destroyed by another client (`xkill`): there is nothing
                // left to destroy, but the window still closes and lets go of
                // its handler.
                if self.native.get() == NativeWindow::Live {
                    self.native.set(NativeWindow::DestroyedByServer);
                }
                self.close();
            }
            Event::ConfigureNotify(_) => {
                self.resize_sync.borrow_mut().configured();
                self.record.borrow_mut().normal.answered();
                self.mark_stale();
            }
            Event::UnmapNotify(_) => {
                self.mapped.set(false);
                self.mark_stale();
            }
            Event::ReparentNotify(_) | Event::FocusIn(_) | Event::FocusOut(_) => self.mark_stale(),
            _ => {}
        }
    }

    /// Let go of the window at the platform's end: closed to commands, its
    /// handler released and its X window destroyed after, without `closed`,
    /// which only a close delivers.
    fn release(&self) {
        self.closed.set(true);
        self.forget_features();
    }
}

/// What the server holds of a window, read back in one batch.
struct ServerRead {
    /// The content's top-left corner on the root window.
    origin: Point<i32>,
    content: Size<i32>,
    frame: FrameExtents,
    map_state: MapState,
    wm_state: Option<WmState>,
    net_state: NetWmState,
    /// The level `_NET_WM_STATE` keeps the window at.
    level: WindowLevel,
    focused: bool,
    active: bool,
}

impl Drop for X11Window {
    fn drop(&mut self) {
        // The handler may own the window's renderer, whose surface names the
        // window: it goes first, then the X window. A delivery queued ahead
        // of the release may panic: the drop still finishes (a panic out of
        // a drop while unwinding aborts).
        self.closed.set(true);
        crate::owner::panic_boundary::contain_owner_callback(|| self.retire());
    }
}
