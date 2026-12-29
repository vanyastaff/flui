//! The X11 host's loop (ADR-0151 §10, §11): one connection to the X server,
//! read on the owner thread, and a doorbell beside it that wakes the loop.
//!
//! # The connection
//!
//! [`X11Connection`] is the libxcb connection the loop reads every event of
//! and the windows send their requests on. It is one per platform, is made
//! when the platform is, and only the owner thread reads it: whatever another
//! reader takes off the socket, `poll` never tells of. A window's surface
//! therefore names a second one as its display, [`DriverConnection`], which a
//! graphics driver reads as it likes.
//!
//! # The loop
//!
//! `X11Loop::run` waits in `poll` on two descriptors, the connection and the
//! doorbell (an eventfd), with no timeout but a deadline something is owed at
//! (the application's wake deadline, a drag's fetch, a window's wait for a
//! mode change or a shown frame, a held key's repeat): an idle application
//! costs no CPU. A turn of the loop:
//!
//! 1. reads the doorbell, before anything it rang for is read, so a ring that
//!    lands while the turn runs leaves the doorbell readable for the next one;
//! 2. delivers a wake deadline that came due as a frame request to every
//!    window ([`WakeDeadline`], which keeps a deadline no frame could service
//!    from spinning the loop);
//! 3. takes the events the server sent, at most [`MAX_TURN_EVENTS`] of them,
//!    and hands each to the features and the windows
//!    ([`LoopWindows::event`]); the rest wait for the next turn;
//! 4. begins the owner turn, delivers what the system's sources queued (host
//!    notices, the portal's colour scheme, a change of the displays), has
//!    each window the turn's events may have changed read itself once
//!    ([`LoopWindows::read_stale`]), and drives the turn (the application's
//!    wake callback, a window's work raised on another thread);
//! 5. delivers the frames the windows asked for whose swap chain has room for them and
//!    whose time has come (ADR-0495, ADR-0514), then
//!    asks the exit policy if a window closed or the application asked again;
//! 6. looks for an event already read, and waits only when none is and no
//!    window's frame can start.
//!
//! `X11Loop::turn` is steps 1 to 5, and the one turn there is: `run` and a
//! test's `pump_for` both take it.
//!
//! A request that waits for its reply (a window reading its state) may read
//! events off the socket into libxcb's queue, where `poll` cannot see them;
//! step 6 takes one before the loop waits, so none waits for an unrelated
//! wake.
//!
//! # What bounds a turn
//!
//! The server is a peer: a stream of its events must not keep the frames, the
//! owner turn or a deadline from their turn. So a turn's work does not grow
//! with what the server sends:
//!
//! - a turn takes at most [`MAX_TURN_EVENTS`] events off the connection;
//! - an event that may change a window's snapshot only marks the window: the
//!   window asks the server for its state once in the turn, after the events,
//!   however many of them named it (`LoopWindows::read_stale`); a change of
//!   what the window manager supports is read once a turn the same way;
//! - the motions of one pointer over one window that came with nothing
//!   between them are one event to every feature, the last, and the input
//!   delivers the earlier ones with it as the positions one move passed
//!   through;
//! - a change of the keymap only marks it: it is read once, before the next
//!   key or as the events end (`LoopInput::settle`);
//! - a handler's panic leaves the rest of the turn's events heard, and the
//!   first goes on after the last of them.
//!
//! # What the loop names
//!
//! It names no feature (ADR-0151 §10). Its windows are the window feature's,
//! reached through [`LoopWindows`]; their input is the input feature's,
//! reached through [`LoopInput`], which hears every event before the windows
//! do; the displays, the preference source and the host notices are what the
//! table makes through [`X11Host`]. A wake from
//! any thread (the owner signal, a window's redraw requester, an exit-policy
//! request) rings the [`Doorbell`].

use std::cell::Cell;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::{self, Rc};
use std::sync::atomic::{AtomicBool, Ordering};

use flui_platform::capability::{Bell, WayBack};
use flui_platform::input::capabilities::InputCapabilities;
use flui_platform::popup::PopupDismissal;
use flui_platform::{Cursor, CursorError, CursorGrab, PlatformFailure};
use std::sync::{Arc, Weak};

use flui_foundation::geometry::{Bounds, DevicePixelRatio};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, PressId};
use flui_platform::transfer::data::DragTransport;
use flui_platform::{
    DisplayRevision, DisplaySnapshot, SessionEndAnswer, SessionEndPhase, SystemNotice,
    SystemPreferences, WindowId,
};
use rustix::event::{EventfdFlags, eventfd};
use rustix::io::Errno;
use x11rb::connection::{Connection as _, RequestConnection};
use x11rb::cookie::VoidCookie;
use x11rb::errors::ReplyError;
use x11rb::protocol::xinput;
use x11rb::protocol::xproto::{ConnectionExt as _, EventMask};
use x11rb::protocol::{ErrorKind, Event, xproto};
use x11rb::xcb_ffi::XCBConnection;

use crate::error::PlatformError;
use crate::executor::NativeExecutor;
use crate::host;
use crate::owner::OpenWindows;
use crate::owner::app_delivery::AppDelivery;
use crate::owner::frame_hold::{FrameHold, deadline_wake};
use crate::owner::linux::ready::wait_for_work;
use crate::owner::linux::single_instance::FirstInstance;
use crate::owner::linux::{LinuxNotices, LinuxPreferences, PortalSlot, SessionLoop, earlier};
use crate::owner::notices::{LifecycleHooks, NoticeChannel, StaleOnWake};
use crate::owner::panic_boundary::contain_owner_callback;
use crate::owner::signal::{OwnerSignal, OwnerTurnSlot};
use crate::owner::wake_deadline::{TurnDeadline, WakeDeadline};
use crate::owner::watch::Watch;
use crate::owner::window_delivery::WindowDelivery;
use crate::owner::{DirectOwnerHooks, OwnerHooks, OwnerPlatform};
use crate::platform::{AppHandler, ExitAnswer, Platform};

mod driver_connection;
mod peers;

pub(crate) use driver_connection::DriverConnection;
pub(crate) use peers::{PeerHeard, PeerInterest, PeerSelect, PeerWindows};

/// The connection to the X server the platform reads events from and its
/// windows send requests on.
pub(crate) struct X11Connection {
    xcb: XCBConnection,
    screen: usize,
}

impl std::fmt::Debug for X11Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Connection")
            .field("screen", &self.screen)
            .finish_non_exhaustive()
    }
}

impl X11Connection {
    /// Connect to the X server `DISPLAY` names, loading libxcb.
    ///
    /// # Errors
    /// [`PlatformError::Init`] when libxcb cannot be loaded, no server answers
    /// or the server lists no screen of the display's number;
    /// [`PlatformError::MissingRequirement`] when it has no RandR 1.5.
    pub(crate) fn connect() -> Result<Arc<Self>, PlatformError> {
        let (xcb, screen) = XCBConnection::connect(None).map_err(|error| PlatformError::Init {
            message: format!("cannot connect to the X server: {error}"),
        })?;
        if xcb.setup().roots.get(screen).is_none() {
            return Err(PlatformError::Init {
                message: format!("the X server lists no screen {screen}"),
            });
        }
        // RandR 1.5 is part of Linux's floor: the monitor list is read with it
        // (ADR-0244 §3).
        crate::version::requirement::randr_version(
            x11rb::protocol::randr::query_version(&xcb, 1, 5)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|version| (version.major_version, version.minor_version)),
        )?;
        Ok(Arc::new(Self { xcb, screen }))
    }

    /// The connection, for requests.
    pub(crate) fn xcb(&self) -> &XCBConnection {
        &self.xcb
    }

    /// The number of the screen the platform's windows open on.
    pub(crate) fn screen_number(&self) -> usize {
        self.screen
    }

    /// The screen the platform's windows open on.
    pub(crate) fn screen(&self) -> &xproto::Screen {
        self.xcb
            .setup()
            .roots
            .get(self.screen)
            .expect("BUG: the screen was checked when the connection was made")
    }

    /// The root window of the screen.
    pub(crate) fn root(&self) -> xproto::Window {
        self.screen().root
    }

    /// Whether `window` is a peer's: another client's window, not the root.
    /// A window a peer names (a window manager's check window or selection
    /// owner, a transfer's requestor) is any id that peer chose to write, and
    /// the platform selects its events, which only a peer's window may have
    /// selected for it.
    ///
    /// The events a client selects on a window are one mask per client, and
    /// selecting replaces it: a window this connection made hears what its
    /// own feature selected, and the root what the windows selected
    /// (`X11Windows::new`). The server gives each client a range of ids, and
    /// every resource the client makes is numbered in it.
    pub(crate) fn is_peers(&self, window: xproto::Window) -> bool {
        let setup = self.xcb.setup();
        let made_here = window & !setup.resource_id_mask == setup.resource_id_base;
        window != self.root() && !made_here
    }
}

/// What a checked selection of events on a window came to
/// ([`select_checked`]).
#[derive(Debug)]
pub(crate) enum WindowSelection {
    /// The server selects the mask.
    Selected,
    /// The window is not there (`BadWindow`).
    Gone,
    /// The request failed otherwise: the connection, or another refusal.
    Failed(ReplyError),
}

/// Select `mask` on `window`, any client's, through `connection`, and wait
/// for the server's answer. Another client's window may be destroyed before
/// the selection reaches the server; its `DestroyNotify` then went to nobody
/// that asked for it, and only the refusal tells ([`WindowSelection::Gone`]). Every
/// feature that hears another client's window to learn its end selects
/// through this, on the platform's connection or on one of its own.
pub(crate) fn select_checked<C: RequestConnection + ?Sized>(
    connection: &C,
    window: xproto::Window,
    mask: EventMask,
) -> WindowSelection {
    let selected = connection
        .change_window_attributes(
            window,
            &xproto::ChangeWindowAttributesAux::new().event_mask(mask),
        )
        .map_err(ReplyError::from)
        .and_then(VoidCookie::check);
    match selected {
        Ok(()) => WindowSelection::Selected,
        Err(ReplyError::X11Error(error)) if error.error_kind == ErrorKind::Window => {
            WindowSelection::Gone
        }
        Err(error) => WindowSelection::Failed(error),
    }
}

/// What wakes the loop from any thread: an eventfd the loop waits on beside
/// the connection.
#[derive(Clone)]
pub(crate) struct Doorbell(Arc<OwnedFd>);

impl std::fmt::Debug for Doorbell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Doorbell").finish_non_exhaustive()
    }
}

impl Doorbell {
    fn try_new() -> Result<Self, PlatformError> {
        eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)
            .map(|fd| Self(Arc::new(fd)))
            .map_err(|error| PlatformError::Init {
                message: format!("cannot create the X11 loop's wake descriptor: {error}"),
            })
    }

    /// Wake the loop. The descriptor stays readable until the loop reads it,
    /// so a ring is never lost, and rings before the read are one wake.
    pub(crate) fn ring(&self) -> Result<(), PlatformError> {
        match rustix::io::write(self.0.as_fd(), &1_u64.to_ne_bytes()) {
            // A full counter is a pending wake already.
            Ok(_) | Err(Errno::AGAIN) => Ok(()),
            Err(error) => Err(PlatformError::EventLoop {
                message: format!("cannot wake the X11 loop: {error}"),
            }),
        }
    }

    /// Take the rings so far; the loop reads it before it reads what they
    /// asked for.
    fn answer(&self) {
        let mut count = [0_u8; 8];
        match rustix::io::read(self.0.as_fd(), &mut count) {
            Ok(_) | Err(Errno::AGAIN) => {}
            Err(error) => tracing::error!(%error, "cannot read the X11 loop's wake descriptor"),
        }
    }
}

/// What the X11 host's table makes for its loop (ADR-0151 §10): the displays,
/// the channel system notices take, the Settings portal's source and the
/// sources of the host's notices. The loop holds each in a field typed by a
/// hook declared here, and names no feature.
pub(crate) trait X11Host: 'static {
    /// The arguments the application was launched with, without its own
    /// name: what a registered scheme or file type hands it
    /// ([`launch_arguments`](crate::owner::launch_arguments)).
    fn launch_arguments() -> Vec<std::ffi::OsString>;

    /// The displays: the X server's outputs, read on a connection of their own.
    fn displays() -> Arc<dyn HostDisplays>;

    /// The channel the host's notices take to the application.
    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel>;

    /// The Settings portal's preferences, observed on `executor` and waking
    /// the owner behind `signal`; started as the loop runs.
    fn preferences(
        executor: &NativeExecutor,
        signal: &Arc<OwnerSignal>,
    ) -> Arc<dyn LinuxPreferences>;

    /// The settings the desktop publishes on the screen of `peers`, made on the
    /// thread that builds the loop, hearing their manager through `peers`.
    fn settings(peers: &Rc<PeerWindows>) -> Rc<dyn LoopSettings>;

    /// The sources of the host's notices (logind, memory pressure), started
    /// once the application can hear what they report.
    fn host_notices(executor: &NativeExecutor, signal: &Arc<OwnerSignal>) -> Arc<dyn LinuxNotices>;

    /// The windows' input on `connection`: the pointers, the keyboard and
    /// the cursor, made on the thread that builds the loop. Every key goes
    /// through `text`.
    fn input(connection: &Arc<X11Connection>, text: Rc<dyn LoopText>) -> Rc<dyn LoopInput>;

    /// The windows' text input: the input method's D-Bus input context,
    /// reached on `executor`, which rings `doorbell` when the input method
    /// sent something. Made on the thread that builds the loop.
    fn text(
        connection: &Arc<X11Connection>,
        executor: &NativeExecutor,
        doorbell: &Doorbell,
    ) -> Rc<dyn LoopText>;

    /// The clipboard and the primary selection: the `CLIPBOARD` and
    /// `PRIMARY` selections, owned and read on a connection and a thread of
    /// their own, which ring `doorbell` when the application's primary
    /// selection is asked for. Made on the thread that builds the loop.
    ///
    /// # Errors
    /// [`PlatformError::Init`] when its connection, window or thread cannot
    /// be made.
    fn clipboard(doorbell: &Doorbell) -> Result<Rc<dyn LoopClipboard>, PlatformError>;

    /// The windows' drag and drop on the connection of `peers`: XDND drops on
    /// them, made on the thread that builds the loop, hearing the peers'
    /// windows it needs through `peers`, which the windows and the loop share,
    /// and ringing `doorbell` when work started off the loop has a deadline
    /// for it.
    ///
    /// # Errors
    /// [`PlatformError::Init`] when its atoms cannot be interned.
    fn drag(
        peers: &Rc<PeerWindows>,
        doorbell: &Doorbell,
    ) -> Result<Rc<dyn LoopDrag>, PlatformError>;
}

/// The settings a desktop publishes on the X screen, the preference feature's
/// (ADR-0151 §10): the loop hands it every event but a refused request's, then
/// has it settle the turn. What the settings name holds over the portal.
pub(crate) trait LoopSettings {
    /// Mark what `event` says may have changed.
    fn event(&self, event: &Event);

    /// Read what the turn's events marked, once, calling `changed` when that
    /// changed what a preference reads.
    fn settle(&self, changed: &dyn Fn());

    /// How long the desktop lets a double click take, where the screen's
    /// settings say.
    fn double_click_interval(&self) -> Option<std::time::Duration>;
}

/// The drag and drop of the X11 loop's windows, the drag feature's (ADR-0151
/// §10): the platform's one data-transfer source, which the loop hands
/// every event before the input, and which a window tells as it opens and
/// closes. A fetch it waits on has a deadline the loop wakes for. Every
/// method runs on the owner thread, and none runs user code with a borrow
/// of its own held.
pub(crate) trait LoopDrag: DragTransport {
    /// The drag source of `window`, whose sessions run on this transfer.
    fn drag_source(
        self: Rc<Self>,
        window: WindowRef,
    ) -> Rc<dyn flui_platform::transfer::drag::PlatformDragSource>;

    /// `target` opened: drags over it are offered to it from now on.
    fn window_opened(&self, target: InputTarget);

    /// `window` closed: a drag over it ends with nothing told.
    fn window_closed(&self, window: WindowRef);

    /// `window` shows the popup of X id `popup`: a drag over it is told to the window, at a point
    /// of the window's content (ADR-0536 §6).
    fn popup_opened(&self, popup: xproto::Window, window: WindowRef);

    /// The popup of X id `popup` goes: a drag over it leaves the window.
    fn popup_closed(&self, popup: xproto::Window);

    /// An event the server sent; `true` when it was the drag's alone.
    fn event(&self, event: &Event) -> bool;

    /// The server destroyed `window`, any client's: a drag over the windows
    /// whose source it was ends as if it left, a dropped offer of it answers
    /// its requests [`TransferError::SourceGone`], and the `INCR` answers
    /// the session wrote to it are let go of.
    ///
    /// [`TransferError::SourceGone`]: flui_platform::transfer::data::TransferError::SourceGone
    fn window_destroyed(&self, window: xproto::Window);

    /// The windows whose press a session took since the last call, which
    /// the loop has the input end: no release reaches them.
    fn pointers_taken(&self) -> Vec<xproto::Window>;

    /// When the first fetch under way, or the session's wait for its
    /// target, times out.
    fn deadline(&self) -> Option<web_time::Instant>;

    /// End the fetches whose time is out at `now`, or whose request was
    /// dropped, and stop hearing the drag sources nothing names any more.
    /// The loop calls it at the end of every turn.
    fn expire(&self, now: web_time::Instant);
}

/// What the loop asks of the clipboard, the clipboard feature's: what
/// [`Platform::clipboard`] and
/// [`Platform::primary_selection`] hand
/// out, and the turn's answer for the application's primary selection,
/// which the application offers as a closure only the owner thread may
/// call.
pub(crate) trait LoopClipboard:
    host::NativeClipboard + host::NativePrimarySelection
{
    /// Answer the requests for the application's primary selection that
    /// rang the doorbell, asking its text with no lock of the loop or of
    /// the clipboard held.
    fn deliver(&self);
}

/// A key the input method sends the window itself (IBus `ForwardKeyEvent`,
/// Fcitx5 `ForwardKey`): one it made in place of a key it was asked about,
/// or one it let through after answering that it took it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ForwardedKey {
    /// Its keysym, as the input method made it.
    pub(crate) keysym: u32,
    /// Its X key code (the kernel's plus 8), when the input method names
    /// one: IBus does, Fcitx5 does not.
    pub(crate) keycode: Option<u8>,
    /// The X modifier mask the input method sends with it.
    pub(crate) state: u16,
    /// A release, not a press.
    pub(crate) release: bool,
}

/// Types a key the input method forwards into a window, as the input reads
/// keys (ADR-0151 §10: the owner declares it, the input serves it, and the
/// text input reaches it only through this seam).
pub(crate) trait KeyTypist {
    /// Deliver `key` to `window` as a key the user typed; nothing when the
    /// window has gone or no keyboard is read.
    fn type_key(&self, window: WindowRef, key: ForwardedKey);
}

/// The input of the X11 loop's windows, the input feature's (ADR-0151 §10):
/// the loop hands it every event first, and a window tells it as it opens
/// and closes and sets its cursor through it. Every method runs on the owner
/// thread, and none runs user code with a borrow of its own held.
pub(crate) trait LoopInput: KeyTypist {
    /// What a window's input can deliver here; the devices present it reads
    /// from the input itself once it is open ([`Self::window_opened`]).
    fn capabilities(&self) -> InputCapabilities;

    /// `target` opened: its input is selected and delivered to it from now
    /// on.
    fn window_opened(&self, target: InputTarget);

    /// `window` closed: nothing is delivered to it any more.
    fn window_closed(&self, window: WindowRef);

    /// `popup` is on the screen: its input is selected and delivered through its window from now
    /// on. One a press opened takes the pointer and the keyboard at the time of that press, from
    /// whatever else of the application held them; one no press the input still knows opened
    /// takes nothing.
    ///
    /// # Errors
    /// [`PopupGrabRefused`] when the server gives them to nobody new. The popup takes nothing then,
    /// and is still told of until [`Self::popup_closed`].
    fn popup_opened(
        &self,
        popup: LoopPopup,
        opened_by: Option<PressId>,
    ) -> Result<(), PopupGrabRefused>;

    /// The page of the popup of X id `xid` is at `page` of its window now.
    fn popup_placed(&self, xid: xproto::Window, page: Bounds<i32>);

    /// The popup of X id `xid` goes: nothing is delivered to it any more, and what it holds of the
    /// pointer and the keyboard is let go of.
    fn popup_closed(&self, xid: xproto::Window);

    /// A button is up, whoever takes the event: a press that outlived the menu it closed holds the
    /// pointer no more.
    fn button_released(&self, release: &xinput::ButtonReleaseEvent);

    /// A press on the chrome of a window is a press outside for the menu that holds the pointer,
    /// and is spent on it. `false` when no menu holds it.
    fn dismiss_menu(&self) -> bool;

    /// An event the server sent, other than a pointer's motion; `true` when
    /// it was input's alone, `false` when the windows hear it too (a focus
    /// change the input also follows).
    fn event(&self, event: &Event) -> bool;

    /// A run of one pointer's motions over one window, delivered as one move
    /// through them; `true` when it was input's alone.
    fn motions(&self, run: &Heard<'_>) -> bool;

    /// The turn's events are heard: what they marked changed and left to be
    /// read once (the keymap) is read now.
    fn settle(&self);

    /// An OS drag session took the pointer from `window` mid-press: its
    /// contacts end with their capture lost, since no release will reach them.
    fn pointer_taken(&self, window: xproto::Window);

    /// Show `cursor` over `window`.
    ///
    /// # Errors
    /// What [`PlatformWindow::set_cursor`](flui_platform::PlatformWindow::set_cursor)
    /// reports.
    fn set_cursor(&self, window: WindowRef, cursor: &Cursor) -> Result<(), CursorError>;

    /// Hold the pointer for `window`, which has the keyboard focus, as
    /// `grab` asks, after letting go of what any window held;
    /// [`CursorGrab::None`] only lets go. The input lets a grab go itself
    /// when its window loses the focus, is unmapped or closes.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`] when the server refuses the grab (another
    /// client holds the pointer); nothing is held then.
    fn hold_pointer(&self, window: WindowRef, grab: CursorGrab) -> Result<(), PlatformFailure>;

    /// Let go of the pointer if `window` holds it: the window is hidden, or
    /// hands the pointer to the window manager.
    fn let_pointer_go(&self, window: WindowRef);

    /// What `window` holds of the pointer now.
    fn pointer_grab(&self, window: WindowRef) -> CursorGrab;

    /// The active keyboard layout's name; empty before a keymap came.
    fn keyboard_layout(&self) -> String;

    /// Call `callback` on the owner thread each time the layout changes.
    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>);
}

/// One key as the input read it, which the text input hands to the window's
/// input method before the window hears it (ADR-0151 §10: the input names no
/// text, and the text no input).
pub(crate) struct X11Key {
    /// The window the key was typed into.
    pub(crate) window: WindowRef,
    /// Its keysym in the keyboard's state as it was typed.
    pub(crate) keysym: u32,
    /// Its X key code (the kernel's plus 8).
    pub(crate) keycode: u8,
    /// The X modifier mask as it was typed.
    pub(crate) state: u16,
    /// A release, not a press.
    pub(crate) release: bool,
    /// The server's time on it.
    pub(crate) time: xproto::Timestamp,
    /// Hand the key to the window's handler: application code.
    pub(crate) deliver: Box<dyn FnOnce()>,
}

impl std::fmt::Debug for X11Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Key")
            .field("window", &self.window)
            .field("keysym", &self.keysym)
            .field("release", &self.release)
            .finish_non_exhaustive()
    }
}

/// The windows' text input, the text feature's (ADR-0151 §10): the input
/// method each window's focused field composes with. The input hands it
/// every key, which it delivers now or once the input method has answered
/// for it, in the order the keys came. Every method runs on the owner
/// thread, and none runs user code with a borrow of its own held.
pub(crate) trait LoopText {
    /// `window` opened at `scale`, its text `text`, the window's text
    /// position's: its field reaches the input method from now on, and a
    /// key the input method forwards reaches the window through `typist`.
    fn window_opened(
        &self,
        window: WindowRef,
        scale: WindowScale,
        text: Option<Rc<dyn X11WindowText>>,
        typist: rc::Weak<dyn KeyTypist>,
    );

    /// `window` closed: nothing more reaches it, and its keys still held
    /// are delivered.
    fn window_closed(&self, window: WindowRef);

    /// An event the server sent, which the windows and the input hear too:
    /// a window's focus is the input method's.
    fn event(&self, event: &Event);

    /// A key the input read, delivered now or once the input method answered
    /// for it.
    fn key(&self, key: X11Key);

    /// A pointer or touch press reaches the window of X id `xid`, which may
    /// move its caret: the keys it holds are typed first, in order, so the
    /// user's edits keep the order they were made in.
    fn pointer_pressed(&self, xid: xproto::Window);

    /// Apply what the input method sent since the last turn, and deliver
    /// the keys whose answer came or whose time is out at `now`.
    fn deliver(&self, now: web_time::Instant);

    /// When the first key held runs out of time.
    fn deadline(&self) -> Option<web_time::Instant>;

    /// The loop ends: the input method hears no more and the keys still held
    /// go undelivered.
    fn release(&self);
}

/// A window's text as the loop's text input reaches it: the text position's
/// state of the window, which the text input knows by its own type.
pub trait X11WindowText: std::any::Any {}

/// A text input with no input method: each key goes to its window as it
/// comes, for a test of the input alone.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct KeysAsTyped;

/// With no input method nothing is forwarded: a window no key reaches this
/// way, for a test of a text input whose keys all arrive as typed.
#[cfg(test)]
impl KeyTypist for KeysAsTyped {
    fn type_key(&self, _: WindowRef, _: ForwardedKey) {}
}

#[cfg(test)]
impl LoopText for KeysAsTyped {
    fn window_opened(
        &self,
        _: WindowRef,
        _: WindowScale,
        _: Option<Rc<dyn X11WindowText>>,
        _: rc::Weak<dyn KeyTypist>,
    ) {
    }

    fn window_closed(&self, _: WindowRef) {}

    fn event(&self, _: &Event) {}

    fn key(&self, key: X11Key) {
        (key.deliver)();
    }

    fn pointer_pressed(&self, _: xproto::Window) {}

    fn deliver(&self, _: web_time::Instant) {}

    fn deadline(&self) -> Option<web_time::Instant> {
        None
    }

    fn release(&self) {}
}

/// What the input delivers to one window by: the window, its delivery and
/// its scale.
#[derive(Debug, Clone)]
pub(crate) struct InputTarget {
    pub(crate) window: WindowRef,
    pub(crate) delivery: Rc<WindowDelivery>,
    pub(crate) scale: WindowScale,
}

/// A popup of a window as the input hears it (ADR-0536 §6): what the pointers do on its X window
/// is the popup's input, and the keys the server reports there are its window's.
#[derive(Debug, Clone)]
pub(crate) struct LoopPopup {
    /// The window it is of.
    pub(crate) window: WindowRef,
    pub(crate) id: PopupId,
    pub(crate) xid: xproto::Window,
    /// Where on its X window the page is, in device pixels: the shadow around it takes no input.
    pub(crate) page: Bounds<i32>,
    /// Set by the input as the popup is to go: a press landed outside every window of the
    /// application while it held the pointer, or that pointer is no more. The window takes it away
    /// at the turn's read.
    pub(crate) taken_away: Rc<Cell<Option<PopupDismissal>>>,
}

/// The server refused a popup the grab its press asked for: another client holds the pointer or
/// the keyboard, or took them since the press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PopupGrabRefused;

/// A window's scale (device pixels per logical pixel) as the window last
/// read it, which its input, drag and text features read positions with on
/// the owner thread.
#[derive(Debug, Clone)]
pub(crate) struct WindowScale(Rc<Cell<DevicePixelRatio>>);

impl WindowScale {
    /// A window at `scale`.
    pub(crate) fn new(scale: DevicePixelRatio) -> Self {
        Self(Rc::new(Cell::new(scale)))
    }

    /// The scale now.
    pub(crate) fn get(&self) -> DevicePixelRatio {
        self.0.get()
    }

    /// The window is at `scale` now.
    pub(crate) fn set(&self, scale: DevicePixelRatio) {
        self.0.set(scale);
    }
}

/// The clipboard position is the loop's: the clipboard the table made, on
/// its own connection.
impl host::Clipboard<X11Loop> for X11Loop {
    fn clipboard(owner: &X11Loop) -> Rc<dyn host::NativeClipboard> {
        Rc::clone(&owner.clipboard) as Rc<dyn host::NativeClipboard>
    }
}

/// The drag position is the loop's: the drag the table made, the platform's
/// one data-transfer source.
impl host::Drag<X11Loop> for X11Loop {
    fn data_transfer(owner: &X11Loop) -> Rc<dyn DragTransport> {
        Rc::clone(&owner.drag) as Rc<dyn DragTransport>
    }
}

/// The primary selection position is the loop's too: X11 always has
/// `PRIMARY`, on the clipboard's connection.
impl host::PrimarySelection<X11Loop> for X11Loop {
    fn primary_selection(owner: &X11Loop) -> Option<Rc<dyn host::NativePrimarySelection>> {
        Some(Rc::clone(&owner.clipboard) as Rc<dyn host::NativePrimarySelection>)
    }
}

/// The input position is the loop's: the input the table made, which keeps
/// the keyboard's layout.
impl host::Input<X11Loop> for X11Loop {
    fn keyboard_layout(owner: &X11Loop) -> String {
        owner.input.keyboard_layout()
    }

    fn on_keyboard_layout_change(owner: &X11Loop, callback: Box<dyn FnMut()>) {
        owner.input.on_keyboard_layout_change(callback);
    }
}

/// The displays as the X11 loop keeps them: the snapshot, and the watch that
/// wakes the owner when the outputs change. A wake from sleep marks them
/// stale.
pub(crate) trait HostDisplays: StaleOnWake {
    /// The display snapshot.
    ///
    /// # Errors
    /// [`PlatformError::Displays`] when the server cannot be read.
    fn snapshot(&self) -> Result<DisplaySnapshot, PlatformError>;

    /// Watch the outputs until the returned watch drops, waking the owner
    /// behind `signal` when they change.
    fn observe(self: Arc<Self>, signal: &Arc<OwnerSignal>) -> Watch;
}

/// The windows the X11 loop holds through its hook: the window feature's,
/// which opens and keeps them (ADR-0151 §10). Every method runs on the owner
/// thread, with no lock of the loop held.
pub(crate) trait LoopWindows: OpenWindows {
    /// An event the server sent. The window it names handles it; an event of
    /// the root window may concern every window. One that may change a
    /// window's snapshot marks the window and reads nothing:
    /// [`read_stale`](Self::read_stale) does, once a turn.
    fn event(&self, event: &Event);

    /// The table of peers' windows the windows hear through: the loop and
    /// the drag take theirs from it, so every feature selects into one table.
    fn peers(&self) -> &Rc<PeerWindows>;

    /// Each window an event of this turn, or [`refresh`](Self::refresh),
    /// marked, or whose wait for a mode change passed
    /// ([`wait_deadline`](Self::wait_deadline)), reads itself again, once,
    /// and its handler hears `state_changed` for a new revision; what the
    /// window manager supports is read first, once, if an event said it may
    /// have changed.
    fn read_stale(&self);

    /// The earliest instant a window stops waiting: for the window manager
    /// to carry out a mode change it asked for, for the server to show the frame of
    /// a resize it is to answer, or for its swap chain to take the frame it asked
    /// for. It does what is left at [`read_stale`](Self::read_stale) or
    /// [`deliver_frames`](Self::deliver_frames): the loop wakes for it.
    fn wait_deadline(&self) -> Option<web_time::Instant>;

    /// A pointer event the server sent, asked before the input hears it:
    /// `true` when a window took it for its chrome (a press on a title bar or
    /// a resize border the application draws, and that press's release), so
    /// the input never hears it (ADR-0286 §10).
    fn chrome_event(&self, event: &Event) -> bool;

    /// Deliver a frame request to every window that asked for one since the
    /// last call, whose swap chain has room for it and whose time has come (ADR-0514).
    fn deliver_frames(&self);

    /// Whether a window's frame can start now, so the loop must not wait. One
    /// its swap chain holds back cannot: the server's completion of a present wakes
    /// the loop, or [`wait_deadline`](Self::wait_deadline).
    fn wants_frame(&self) -> bool;

    /// What holds back a frame asked of every window now, the soonest of them;
    /// `None` without a window.
    fn frame_hold(&self) -> Option<FrameHold>;

    /// The application's wake deadline came due: every window is asked for a
    /// frame, the one path the deadline's work reaches.
    fn redraw_for_deadline(&self);

    /// Whether a window closed since the last call.
    fn take_closed(&self) -> bool;

    /// What every window reads beside its own reports changed (the displays):
    /// each is marked, and reads itself again at
    /// [`read_stale`](Self::read_stale).
    fn refresh(&self);

    /// What the windows follow of the system's `preferences` may have changed: the colour
    /// scheme, whether the machine saves energy, and `double_click`, how long a double click
    /// takes: what the screen's settings name, else what `preferences` does.
    fn observe_preferences(
        &self,
        preferences: &dyn LinuxPreferences,
        double_click: Option<std::time::Duration>,
    );

    /// How many frames the windows' handlers produced.
    fn frames(&self) -> u64;

    /// The loop ends: each window still open is let go of, its native window
    /// destroyed once its handler is.
    fn release(&self);

    /// Whether a window is open and shown. A later launch that opens nothing,
    /// made while none is, asks the application to reopen; a window the
    /// application hid stays hidden until it shows the window itself.
    fn shows_any(&self) -> bool;

    /// Another instance of the application was launched and handed its
    /// launch over: bring a shown window forward, at the time `token`, the
    /// launcher's startup id, names, else now.
    fn activate_forwarded(&self, token: Option<&str>);

    /// Bring windows forward at the time of what the user chose of the
    /// application's outside its windows, which `way_back` holds.
    fn keep_way_back(&self, way_back: WayBack);
}

/// The X11 host's loop: the connection, the doorbell, and what the table made
/// for it.
pub struct X11Loop {
    connection: Arc<X11Connection>,
    /// What the features asked to hear of peers' windows, which the loop
    /// clears of each window the server destroyed.
    peers: Rc<PeerWindows>,
    doorbell: Doorbell,
    signal: Arc<OwnerSignal>,
    /// The application's wake callback between owner turns.
    turn: Rc<OwnerTurnSlot>,
    app: Rc<AppDelivery>,
    notices: Rc<dyn NoticeChannel>,
    displays: Arc<dyn HostDisplays>,
    windows: Rc<dyn LoopWindows>,
    input: Rc<dyn LoopInput>,
    text: Rc<dyn LoopText>,
    clipboard: Rc<dyn LoopClipboard>,
    drag: Rc<dyn LoopDrag>,
    settings: Rc<dyn LoopSettings>,
    start_preferences: fn(&NativeExecutor, &Arc<OwnerSignal>) -> Arc<dyn LinuxPreferences>,
    start_host_notices: fn(&NativeExecutor, &Arc<OwnerSignal>) -> Arc<dyn LinuxNotices>,
    background_executor: NativeExecutor,
    /// The preference source while the loop runs.
    portal: PortalSlot,
    /// The application asked for its exit policy again.
    exit_reevaluation: Arc<AtomicBool>,
    /// The thread that built the platform, which its windows belong to and
    /// which alone runs the loop.
    affinity: flui_foundation::OwnerAffinity,
    /// The application's name on the session bus, while this process is its
    /// one instance: the launches later processes hand over.
    instance: Option<FirstInstance>,
}
// Owner-local (ADR-0327 §5): the loop, its input, input method and clipboard
// never leave the thread that built them.
static_assertions::assert_not_impl_any!(X11Loop: Send, Sync);

impl std::fmt::Debug for X11Loop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("X11Loop")
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

impl X11Loop {
    /// The loop of host `H` whose windows are `windows`, the window
    /// feature's: it and its drag hear peers' windows through the table the
    /// windows hear through ([`LoopWindows::peers`]), and talk to the server
    /// on that table's connection. The calling
    /// thread owns it: the platform's windows belong to it and it alone runs
    /// the loop. `instance`, when this process is its application's one
    /// instance, hands the loop the launches later processes forward.
    ///
    /// # Errors
    /// [`PlatformError::Init`] when the doorbell cannot be made.
    pub(crate) fn try_new<H: X11Host>(
        windows: Rc<dyn LoopWindows>,
        executor: NativeExecutor,
        instance: Option<FirstInstance>,
    ) -> Result<Self, PlatformError> {
        let peers = Rc::clone(windows.peers());
        let connection = Arc::clone(peers.connection());
        let doorbell = Doorbell::try_new()?;
        let rung = doorbell.clone();
        let signal = OwnerSignal::new(Arc::new(move || rung.ring()));
        if let Some(instance) = &instance {
            instance.attach(&signal);
        }
        let app = Rc::new(AppDelivery::new());
        // What launched the application waits for its `ready`.
        app.opened(crate::owner::launch_arguments::launched_by(
            H::launch_arguments(),
        ))
        .or_contain((), "the launch's arguments");
        let notices = H::notices(&app);
        let displays = H::displays();
        let background_executor = executor;
        let text = H::text(&connection, &background_executor, &doorbell);
        let input = H::input(&connection, Rc::clone(&text));
        let clipboard = H::clipboard(&doorbell)?;
        let drag = H::drag(&peers, &doorbell)?;
        let settings = H::settings(&peers);
        notices.mark_held_stale_on_wake(Arc::downgrade(&displays) as Weak<dyn StaleOnWake>);
        let affinity = flui_foundation::OwnerAffinity::new();
        affinity.bind_current();
        Ok(Self {
            connection,
            peers,
            doorbell,
            signal,
            turn: Rc::default(),
            app,
            notices,
            displays,
            windows,
            input,
            text,
            clipboard,
            drag,
            settings,
            start_preferences: H::preferences,
            start_host_notices: H::host_notices,
            background_executor,
            portal: PortalSlot::default(),
            exit_reevaluation: Arc::new(AtomicBool::new(false)),
            affinity,
            instance,
        })
    }

    /// Whether the caller is the thread that built the platform, which owns
    /// its windows.
    pub(crate) fn is_owner_thread(&self) -> bool {
        self.affinity.is_owner()
    }

    /// What wakes the loop from another thread.
    pub(crate) fn doorbell(&self) -> &Doorbell {
        &self.doorbell
    }

    /// The owner signal, whose turns deliver what another thread raised.
    pub(crate) fn signal(&self) -> &Arc<OwnerSignal> {
        &self.signal
    }

    /// The owner-turn slot the loop drives its turns over.
    pub(crate) fn turn_slot(&self) -> &Rc<OwnerTurnSlot> {
        &self.turn
    }

    /// The windows' input, which a window opens and closes its input with
    /// and sets its cursor through.
    pub(crate) fn input(&self) -> &Rc<dyn LoopInput> {
        &self.input
    }

    /// The windows' drag and drop, which a window opens and closes as a
    /// drop target with.
    pub(crate) fn drag(&self) -> &Rc<dyn LoopDrag> {
        &self.drag
    }

    /// The windows' text input, which a window opens and closes its field's
    /// input method with.
    pub(crate) fn text(&self) -> &Rc<dyn LoopText> {
        &self.text
    }

    /// The displays, which a window names its display from.
    pub(crate) fn displays(&self) -> &Arc<dyn HostDisplays> {
        &self.displays
    }

    /// The notice channel, which marks a window's state stale on a wake.
    pub(crate) fn notices(&self) -> &Rc<dyn NoticeChannel> {
        &self.notices
    }

    /// Ask the application whether the loop may end now that no window is
    /// open; with no policy of its own, the loop ends, as a desktop loop does.
    fn exit_allowed(&self) -> bool {
        self.app
            .exit_policy()
            .or_resume(ExitAnswer::HostDecides)
            .ends_loop(true)
    }

    /// `read`, the portal's preferences, with what the screen's settings
    /// manager names in their place.
    fn settled(&self, read: SystemPreferences) -> SystemPreferences {
        let Some(interval) = self.settings.double_click_interval() else {
            return read;
        };
        let mut parts = read.into_parts();
        parts.gestures.double_click_interval = Some(interval);
        parts
            .try_into_preferences()
            .expect("BUG: every other preference is as it was read")
    }

    /// How long the desktop lets a double click take: what the screen's
    /// settings manager names, else what the portal does.
    fn double_click_interval(&self, portal: &dyn LinuxPreferences) -> Option<std::time::Duration> {
        self.settings
            .double_click_interval()
            .or_else(|| portal.double_click_interval())
    }

    /// What the portal reported, to each window.
    fn deliver_preferences(&self) {
        if let Some(source) = self.portal.source() {
            let source = source.as_ref();
            self.windows
                .observe_preferences(source, self.double_click_interval(source));
        }
    }

    /// Turn the loop by hand for `span`, each turn the one
    /// [`run`](host::Loop::run) takes, for a test that owns the platform's
    /// thread and opens its windows without running the platform (a window
    /// fixture's `settle`). No application handler is bound, so its
    /// questions go unanswered: no wake deadline arms, and a quit or an exit
    /// the loop would end on ends nothing here.
    ///
    /// # Errors
    /// [`PlatformError::EventLoop`] when the connection fails.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn pump_for(&self, span: std::time::Duration) -> Result<(), PlatformError> {
        let until = web_time::Instant::now() + span;
        let mut turns = Turns::default();
        loop {
            let _: TurnEnd = self.turn(&mut turns, None)?;
            if web_time::Instant::now() >= until {
                return Ok(());
            }
            let wake_at = earlier(Some(until), self.wake_at(&mut turns));
            self.wait(&mut turns, wake_at)?;
        }
    }

    /// One turn of the loop (the module's steps 1 to 5): what `run` and
    /// `pump_for` both take.
    fn turn(
        &self,
        turns: &mut Turns,
        host_notices: Option<&dyn LinuxNotices>,
    ) -> Result<TurnEnd, PlatformError> {
        self.doorbell.answer();
        if turns
            .deadline
            .take_due(web_time::Instant::now(), self.windows.frames())
        {
            self.windows.redraw_for_deadline();
        }
        // A due turn deadline is the owner's turn below, window or not, and
        // asks no window for a frame.
        if turns.turn_deadline.take_due(web_time::Instant::now()) && self.signal.accepting() {
            let _ = self.signal.wake();
        }
        self.dispatch_events(turns)?;
        // The windows hear now what the events said of their swap chains: behind the
        // application's turn a chain would seem to have run empty late.
        let _ = self.windows.frame_hold();
        self.text.deliver(web_time::Instant::now());
        // The application's primary selection is asked for its text here,
        // at the turn, with nothing of the loop held.
        self.clipboard.deliver();
        let turn = self.signal.begin_turn();
        self.read_sources(turns, host_notices);
        self.windows.read_stale();
        if turn.drive_in(&self.turn) {
            return Ok(TurnEnd::Quit);
        }
        self.windows.deliver_frames();
        let reevaluate = self.exit_reevaluation.swap(false, Ordering::AcqRel);
        if (self.windows.take_closed() || reevaluate)
            && self.windows.is_empty()
            && self.signal.accepting()
            && self.exit_allowed()
            // Asked with no lock held, the policy may have opened a
            // window: one opened meanwhile keeps the loop.
            && self.windows.is_empty()
        {
            return Ok(TurnEnd::Quit);
        }
        self.drag.expire(web_time::Instant::now());
        Ok(TurnEnd::Wait)
    }

    /// When the loop wakes with nothing to read: the application's wake
    /// deadline, a drag's fetch, a window's wait for a mode change or for a
    /// frame to be shown, or a held key running out of time.
    fn wake_at(&self, turns: &mut Turns) -> Option<web_time::Instant> {
        let wake_at = earlier(
            self.wake_deadline(&mut turns.deadline),
            self.drag.deadline(),
        );
        let wake_at = earlier(wake_at, self.turn_deadline(&mut turns.turn_deadline));
        let wake_at = earlier(wake_at, self.windows.wait_deadline());
        earlier(wake_at, self.text.deadline())
    }

    /// The instant the application asks for an owner turn at, armed by the
    /// rule of [`TurnDeadline`].
    fn turn_deadline(&self, deadline: &mut TurnDeadline) -> Option<web_time::Instant> {
        let answer = if self.signal.accepting() {
            self.app.turn_deadline().or_resume(None)
        } else {
            None
        };
        deadline.arm(answer)
    }

    /// Hand the turn's events to the features and the windows: those the
    /// connection has, [`MAX_TURN_EVENTS`] at most, so a server that sends
    /// without end leaves the rest of the turn its time. A handler's panic
    /// leaves the events after it heard: they are off the connection, and
    /// nothing else would hear them; the first panic is raised again after
    /// the last.
    fn dispatch_events(&self, turns: &mut Turns) -> Result<(), PlatformError> {
        // A session started since the last turn took its window's press:
        // the input ends it before the events after it, the session's now.
        // The drag handed the windows over, so each hears it though a
        // handler of another panicked.
        let mut failure = FirstPanic::new();
        for window in self.drag.pointers_taken() {
            failure.contain(|| self.input.pointer_taken(window));
        }
        // Nothing is off the connection yet: a failure goes on from here.
        failure.resume();
        read_turn_events(self.connection.xcb(), &mut turns.queued, &mut turns.events).map_err(
            |error| PlatformError::EventLoop {
                message: format!("the X server connection failed: {error}"),
            },
        )?;
        self.hear_all(&turns.events);
        Ok(())
    }

    /// Hand `events`, a turn's, to the features and the windows. They are
    /// off the connection, and nothing else would hear them: whatever one of
    /// them runs (a handler, a listener, a `tracing` subscriber) and however
    /// it fails, the events after it are heard, and the first failure goes
    /// on after the last.
    fn hear_all(&self, events: &[Event]) {
        let mut failure = FirstPanic::new();
        for heard in heard_events(events) {
            failure.contain(|| self.hear(&heard));
        }
        // What the events marked and left to be read once.
        failure.contain(|| self.input.settle());
        failure.contain(|| {
            self.settings.settle(&|| {
                // Refused by a loop that ends: nothing reads a preference again.
                let _ = self.signal.wake();
            });
        });
        failure.resume();
    }

    /// Hand one event to the features that hear it, in their order: a run
    /// of motions is its last to every feature but the input, which reads
    /// the whole run.
    fn hear(&self, heard: &Heard<'_>) {
        let event = heard.event();
        if let Event::Error(error) = event {
            // A request on a window the server no longer has (a property
            // read racing a close): the request's own reply says so too.
            tracing::debug!(?error, "the X server refused a request");
            return;
        }
        if let Event::XinputButtonRelease(release) = event {
            self.input.button_released(release);
        }
        let mut failure = FirstPanic::new();
        self.settings.event(event);
        // A peer's window that is gone takes what the features heard of it,
        // and ends what the drag held of it. A window's handler that panics
        // as the drag tells it still leaves the event to the windows, whose
        // own window it may be.
        if let Event::DestroyNotify(destroyed) = event {
            self.peers.peer_destroyed(destroyed.window);
            failure.contain(|| self.drag.window_destroyed(destroyed.window));
        }
        // A drag message, or the answer to a fetch, is the drag's alone;
        // the drag contains what a window's handler raises as it hears it.
        // A press a window takes for its chrome reaches neither the text
        // input nor the input, nor does its release. A panic in either
        // goes on as soon as it is caught, as the event's own failure.
        if failure.contain(|| self.drag.event(event)) != Some(false)
            || failure.contain(|| self.windows.chrome_event(event)) != Some(false)
        {
            failure.resume();
            return;
        }
        // The text input hears a focus change before the input ends the
        // keyboard's keys there, so a key it holds reaches the window
        // first. A handler's panic in what the text input or the input
        // delivered still leaves the windows the event, a focus change
        // they follow too; the first panic is raised again after.
        failure.contain(|| self.text.event(event));
        let input = || match event {
            Event::XinputMotion(_) => self.input.motions(heard),
            _ => self.input.event(event),
        };
        if failure.contain(input) != Some(true) {
            failure.contain(|| self.windows.event(event));
        }
        failure.resume();
    }

    /// Deliver what the system's sources queued for the owner: the host's
    /// notices, the portal's colour scheme, and a change of the displays,
    /// which every window reads itself again for.
    fn read_sources(&self, turns: &mut Turns, host_notices: Option<&dyn LinuxNotices>) {
        if let Some(host_notices) = host_notices {
            host_notices.deliver(self);
        }
        self.deliver_forwarded();
        self.deliver_preferences();
        match self.displays.snapshot() {
            Ok(snapshot) if turns.displays != Some(snapshot.revision()) => {
                turns.displays = Some(snapshot.revision());
                self.windows.refresh();
            }
            Ok(_) => {}
            Err(error) => tracing::debug!(%error, "the displays cannot be read"),
        }
    }

    /// Deliver the launches later processes forwarded: what each opens
    /// reaches the application as running, then a window comes forward at
    /// the time the launch's startup id names.
    fn deliver_forwarded(&self) {
        let Some(instance) = &self.instance else {
            return;
        };
        // One launch at a time, each answered before any handler it reaches
        // runs: one waiting behind a handler that blocks stays withdrawable,
        // so its caller never runs on its own while this instance opens it.
        // A launch that opens nothing asks an application that shows no
        // window (one that outlives its last, or hid it) to reopen.
        while instance.has_waiting() {
            let Some((forwarded, delivery)) = instance.take_next() else {
                break;
            };
            if crate::owner::single_instance::hand_on_forwarded(
                &self.app,
                forwarded.opened(),
                delivery,
                || self.windows.shows_any(),
            ) {
                self.windows.activate_forwarded(forwarded.token.as_deref());
            }
        }
    }

    /// Wait until the server or the doorbell has something, or until
    /// `deadline`. Events a turn's requests left queued, and a window waiting
    /// for a frame, mean no wait.
    fn wait(
        &self,
        turns: &mut Turns,
        deadline: Option<web_time::Instant>,
    ) -> Result<(), PlatformError> {
        let connection = self.connection.xcb();
        let before = before_wait(connection, || self.windows.wants_frame()).map_err(|error| {
            PlatformError::EventLoop {
                message: format!("the X server connection failed: {error}"),
            }
        })?;
        match before {
            BeforeWait::Event(event) => {
                turns.queued = Some(event);
                return Ok(());
            }
            BeforeWait::Frame => return Ok(()),
            BeforeWait::Sleep => {}
        }
        let timeout =
            deadline.map(|deadline| deadline.saturating_duration_since(web_time::Instant::now()));
        // Whatever it came back for, the next turn reads both.
        wait_for_work(connection, false, &self.doorbell.0, timeout)
            .map(|_| ())
            .map_err(|error| PlatformError::EventLoop {
                message: format!("waiting on the X server failed: {error}"),
            })
    }

    /// The loop proper, after the application's bootstrap: until a quit, an
    /// exit the policy allows, or a failed connection.
    fn run_loop(&self, host_notices: Option<&dyn LinuxNotices>) -> Result<(), PlatformError> {
        let mut turns = Turns::default();
        while self.turn(&mut turns, host_notices)? == TurnEnd::Wait {
            let wake_at = self.wake_at(&mut turns);
            self.wait(&mut turns, wake_at)?;
        }
        Ok(())
    }

    /// The instant the application asks the loop to wake at, armed by the
    /// rule of [`WakeDeadline`]: its work is done in the windows' frames, so the loop
    /// wakes for it once one of them can start.
    fn wake_deadline(&self, deadline: &mut WakeDeadline) -> Option<web_time::Instant> {
        let answer = if self.signal.accepting() {
            self.app.wake_deadline().or_resume(None)
        } else {
            None
        };
        let armed = deadline.arm(answer, self.windows.frames());
        deadline_wake(armed, self.windows.frame_hold())
    }
}

/// What a run of the loop keeps from one turn to the next.
#[derive(Default)]
struct Turns {
    /// The event the last wait found already read, where `poll` cannot see
    /// it: the next turn's first.
    queued: Option<Event>,
    /// The events of the turn, whose buffer the next reads into.
    events: Vec<Event>,
    /// The display snapshot the windows last read themselves against.
    displays: Option<DisplayRevision>,
    /// The application's wake deadline as the turns armed it.
    deadline: WakeDeadline,
    /// The application's turn deadline as the turns armed it.
    turn_deadline: TurnDeadline,
}

/// How a turn of the loop ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnEnd {
    /// The loop waits for the next event, wake or deadline.
    Wait,
    /// The application quit, or its last window closed and its exit policy
    /// lets the loop end.
    Quit,
}

/// The most events one turn takes off the connection. A read of the socket
/// brings at most 4 KiB, some 128 events, and a burst of input between two
/// frames is a few dozen; a server that sends more than this in one turn is
/// served over several, with the frames, the owner turn and the deadlines
/// between them.
pub(crate) const MAX_TURN_EVENTS: usize = 256;

/// Read the events of one turn into `events`, emptied first: the one the last
/// wait found, then those the connection has read or reads now,
/// [`MAX_TURN_EVENTS`] at most. What is left stays with the connection, where
/// the wait finds it before it sleeps.
fn read_turn_events<S: WaitSource>(
    source: &S,
    queued: &mut Option<S::Event>,
    events: &mut Vec<S::Event>,
) -> Result<(), S::Error> {
    events.clear();
    events.extend(queued.take());
    while events.len() < MAX_TURN_EVENTS
        && let Some(event) = source.take_event()?
    {
        events.push(event);
    }
    Ok(())
}

/// One event of a turn as the features hear it, with the motions a pointer
/// made on its way to it. Only [`heard_events`] makes one.
#[derive(Debug)]
pub(crate) struct Heard<'a> {
    passed: &'a [Event],
    last: &'a Event,
}

impl<'a> Heard<'a> {
    /// The motions before the last that one pointer made over one window with
    /// nothing between them, oldest first; none for any other event.
    pub(crate) fn passed(&self) -> &'a [Event] {
        self.passed
    }

    /// The event: for a run of motions its last, where the pointer is.
    pub(crate) fn event(&self) -> &'a Event {
        self.last
    }
}

/// A turn's `events` as the features hear them, in order, each run of one
/// pointer's motions as its last: every feature hears where the pointer is,
/// once, and the input alone reads what it passed through. Any other event
/// between two motions keeps them apart, so nothing is heard out of its order.
fn heard_events(events: &[Event]) -> impl Iterator<Item = Heard<'_>> {
    events
        .chunk_by(one_pointers_motions)
        .filter_map(<[Event]>::split_last)
        .map(|(last, passed)| Heard { passed, last })
}

/// Whether `later` is the next motion of the pointer that made `earlier`:
/// XInput 2 motions of one device, from one source, over one window. The one
/// place that says which motions belong together.
fn one_pointers_motions(earlier: &Event, later: &Event) -> bool {
    match (earlier, later) {
        (Event::XinputMotion(earlier), Event::XinputMotion(later)) => {
            (earlier.event, earlier.deviceid, earlier.sourceid)
                == (later.event, later.deviceid, later.sourceid)
        }
        _ => false,
    }
}

/// The connection as the loop's last step before it sleeps sees it.
trait WaitSource {
    type Event;
    type Error: std::fmt::Display;

    /// Send what is buffered. libxcb reads the socket while it writes, so a
    /// flush may move events already on the wire into its own queue, where
    /// `poll` on the socket does not see them.
    fn send(&self) -> Result<(), Self::Error>;

    /// The next event already read, if any.
    fn take_event(&self) -> Result<Option<Self::Event>, Self::Error>;
}

impl WaitSource for XCBConnection {
    type Event = Event;
    type Error = x11rb::errors::ConnectionError;

    fn send(&self) -> Result<(), Self::Error> {
        x11rb::connection::Connection::flush(self)
    }

    fn take_event(&self) -> Result<Option<Event>, Self::Error> {
        self.poll_for_event()
    }
}

/// What the loop does instead of sleeping, if anything.
#[derive(Debug, PartialEq, Eq)]
enum BeforeWait<E> {
    /// An event is already read: deliver it.
    Event(E),
    /// A window waits for a frame.
    Frame,
    /// Nothing is owed: sleep in `poll`.
    Sleep,
}

/// The last step before the loop sleeps: flush first, and only then look for
/// an event already read, since the flush may have read some; a window that
/// waits for a frame keeps it awake too. The other order, an event looked for
/// and then a flush, leaves what the flush read in libxcb's queue while `poll`
/// sleeps on a socket that has nothing new.
fn before_wait<S: WaitSource>(
    source: &S,
    wants_frame: impl FnOnce() -> bool,
) -> Result<BeforeWait<S::Event>, S::Error> {
    source.send()?;
    if let Some(event) = source.take_event()? {
        return Ok(BeforeWait::Event(event));
    }
    if wants_frame() {
        return Ok(BeforeWait::Frame);
    }
    Ok(BeforeWait::Sleep)
}

/// The loop's end, run as `run` returns or unwinds: the owner stops admitting
/// work, the sources stop, every window still open is let go of, and the
/// application hears the quit, then is released.
struct RunGuard<'a> {
    platform: &'a X11Loop,
    display_watch: Option<Watch>,
    preferences: Option<Arc<dyn LinuxPreferences>>,
    host_notices: Option<Arc<dyn LinuxNotices>>,
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        let platform = self.platform;
        platform.signal.close_in(&platform.turn);
        // Admission is closed, so a change a source still reports wakes
        // nobody; now the sources end.
        drop(self.display_watch.take());
        platform.portal.set(None);
        drop(self.preferences.take());
        drop(self.host_notices.take());
        contain_owner_callback(|| platform.text.release());
        contain_owner_callback(|| platform.windows.release());
        // The connection carries the destruction of the windows released
        // above to the server before the handler hears the quit.
        if let Err(error) = platform.connection.xcb().flush() {
            tracing::debug!(%error, "the X server connection failed at the loop's end");
        }
        platform
            .app
            .quit_requested()
            .or_contain((), "the application's quit");
        platform.app.release();
    }
}

impl host::Loop for X11Loop {
    fn run(
        self: Rc<Self>,
        platform: Rc<dyn Platform>,
        handler: Rc<dyn AppHandler>,
    ) -> Result<(), PlatformError> {
        if !self.affinity.is_owner() {
            return Err(PlatformError::EventLoop {
                message: "the X11 platform runs on the thread that built it, which its windows \
                          belong to"
                    .into(),
            });
        }
        tracing::info!("Running the X11 platform");
        self.signal.bind_owner();
        // The delivery holds the platform and the hooks weakly: they live in
        // this frame until the loop ends, declared before the guard so they
        // outlive it and the handler still hears the quit.
        let exit_reevaluation = Arc::clone(&self.exit_reevaluation);
        let doorbell = self.doorbell.clone();
        let hooks: Rc<dyn OwnerHooks> = Rc::new(DirectOwnerHooks::with_signal(
            Rc::clone(&platform),
            Arc::clone(&self.signal),
            &self.turn,
            Arc::new(move || {
                exit_reevaluation.store(true, Ordering::Release);
                if let Err(error) = doorbell.ring() {
                    tracing::error!(%error, "an exit-policy request could not wake the X11 loop");
                }
            }),
        ));
        let mut guard = RunGuard {
            platform: &self,
            display_watch: None,
            preferences: None,
            host_notices: None,
        };
        self.app.bind(handler, &platform, &hooks);
        // The displays and the portal are read before the bootstrap, which
        // opens windows on them and reads the preferences.
        guard.display_watch = Some(Arc::clone(&self.displays).observe(&self.signal));
        let preferences = (self.start_preferences)(&self.background_executor, &self.signal);
        self.portal.set(Some(&preferences));
        guard.preferences = Some(preferences);
        // A window the bootstrap opens starts in the portal's colour scheme,
        // not in the light one it would otherwise wait a turn to leave.
        self.deliver_preferences();
        self.app
            .ready(OwnerPlatform::new(Rc::clone(&platform), Rc::clone(&hooks)))
            .map_err(PlatformError::bootstrap)?;
        self.signal
            .start()
            .map_err(|error| PlatformError::EventLoop {
                message: error.to_string(),
            })?;
        // A sleep or a shutdown that arrived while the bootstrap ran would
        // have held logind's inhibitor with no turn to deliver it, so the
        // sources start only now.
        guard.host_notices = Some((self.start_host_notices)(
            &self.background_executor,
            &self.signal,
        ));
        // A turn's panic leaves the loop here, and the teardown runs; then
        // the exit policy's parked panic, the run's first failure, comes out
        // ahead of it (`AppDelivery::resume_after_run`).
        let mut failure = FirstPanic::new();
        let result = failure.contain(|| self.run_loop(guard.host_notices.as_deref()));
        drop(guard);
        self.app.resume_after_run(failure);
        result.expect("BUG: a loop that raised no panic returned its result")
    }

    fn quit(&self) {
        tracing::info!("Quitting the X11 platform");
        if let Err(error) = self.signal.request_quit() {
            tracing::debug!(%error, "the X11 platform was asked to quit after it stopped");
        }
    }

    fn request_exit_policy_reevaluation(&self) {
        self.exit_reevaluation.store(true, Ordering::Release);
        if let Err(error) = self.doorbell.ring() {
            tracing::error!(%error, "an exit-policy request could not wake the X11 loop");
        }
    }
}

impl SessionLoop for X11Loop {
    fn notice(&self, notice: SystemNotice) {
        self.notices.dispatch(notice);
    }

    fn session_end(&self, phase: SessionEndPhase) -> SessionEndAnswer {
        self.app
            .session_end(phase)
            .or_resume(SessionEndAnswer::Proceed)
    }
}

/// The X11 loop hears its host's lifecycle on its turns; logind cannot be
/// asked to wait for the user, so no session end is held open.
impl LifecycleHooks for X11Loop {
    fn release_session_end(&self) {}
}

/// The displays position is the loop's: the source the table made.
impl host::Displays<X11Loop> for X11Loop {
    fn snapshot(owner: &X11Loop) -> Result<DisplaySnapshot, PlatformError> {
        owner.displays.snapshot()
    }
}

/// The preference position is the loop's: the portal's source, started as the
/// loop runs and read on its owner thread.
impl host::Preferences<X11Loop> for X11Loop {
    fn sample(owner: &X11Loop) -> Result<SystemPreferences, PlatformError> {
        if !owner.affinity.is_owner() {
            return Err(PlatformError::Preferences {
                message: "the system's preferences are read on the X11 platform's owner thread"
                    .into(),
            });
        }
        // A loop that stopped admitting work answers no read: the callbacks
        // it retires as it ends, and code after `run`, see it closed, as on
        // the Wayland host.
        if !owner.signal.accepting() {
            return Err(PlatformError::Preferences {
                message: "the system's preferences require the live X11 loop".into(),
            });
        }
        let portal = owner
            .portal
            .source()
            .ok_or(PlatformError::PreferencesDeferred)?;
        portal.sample().map(|read| owner.settled(read))
    }

    fn delivered(owner: &X11Loop, values: &SystemPreferences) {
        if let Some(source) = owner.portal.source() {
            source.delivered(values);
        }
    }
}

impl host::Launch for X11Loop {
    /// Only a page has an origin.
    fn page_origin(&self) -> Option<String> {
        None
    }

    fn answers_the_desktop(&self) -> bool {
        self.instance.is_some()
    }

    fn keep_way_back(&self, way_back: WayBack) {
        self.windows.keep_way_back(way_back);
    }

    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        host::environment_launch_value(key)
    }

    /// The server's bell, which a window manager or a sound server may answer
    /// with a sound or a flash of its own (XKB's bell event).
    fn bell(&self) -> Option<Bell> {
        // Not kept alive by the bell: the connection ends with the loop.
        let connection = Arc::downgrade(&self.connection);
        Some(Bell::new(move || {
            let Some(connection) = connection.upgrade() else {
                return;
            };
            let xcb = connection.xcb();
            // Percent 0 is the volume the user set.
            let rung = xcb.bell(0).map(drop).and_then(|()| xcb.flush());
            if let Err(error) = rung {
                tracing::debug!(%error, "the X server's bell is not rung");
            }
        }))
    }
}

/// What a feature reaches one X11 window by: the window's X id, the server's
/// name for it, which the server may give another window once this one is
/// gone, and the identity the platform gave it, which no other window of the
/// platform has. A feature that keeps state of a window keys it by the
/// identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRef {
    pub(crate) xid: xproto::Window,
    pub(crate) id: WindowId,
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use x11rb::protocol::Event;
    use x11rb::protocol::xinput::ButtonPressEvent;

    use super::{
        BeforeWait, MAX_TURN_EVENTS, WaitSource, before_wait, heard_events, read_turn_events,
    };

    /// A window of `platform` and its X id. Hidden: the server is other
    /// cases' too, and a window mapped on it would lie under their pointer.
    fn hidden_window(
        platform: &crate::X11Platform,
    ) -> (std::rc::Rc<dyn crate::host_window::HostWindow>, u32) {
        use flui_platform::WindowOptions;
        use flui_testing::window_handler::RecordingWindowHandler;
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

        use crate::platform::Platform as _;

        let window = platform
            .open_window(
                WindowOptions::default().visible(false),
                RecordingWindowHandler::new(),
            )
            .expect("an X11 window opens");
        let target = window.surface_target();
        let handle = target.window_handle().expect("an open window has a handle");
        let RawWindowHandle::Xcb(handle) = handle.as_raw() else {
            panic!("an X11 window hands out an XCB handle");
        };
        (window, handle.window.get())
    }

    /// The double-click interval of a window's title bar and of the preferences is the
    /// portal's, or the one the settings manager of the screen names while it runs: one
    /// that ran first, changes its settings, is replaced by another or goes is followed
    /// each time, and a value nobody can use leaves the one before it.
    /// Run on the X server `DISPLAY` names; passes as untested where none answers, or
    /// where a desktop's own manager runs, which the test would unseat.
    #[test]
    fn a_settings_manager_says_how_long_a_double_click_takes() {
        use std::os::fd::AsFd as _;
        use std::sync::Arc;

        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{
            ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
            WindowClass,
        };
        use x11rb::rust_connection::RustConnection;
        use x11rb::wrapper::ConnectionExt as _;

        use crate::host;
        use crate::owner::linux::LinuxPreferences;
        use crate::owner::linux::x11::X11Loop;

        let Ok((desktop, screen)) = RustConnection::connect(None) else {
            eprintln!("no X server answers: nothing to run");
            return;
        };
        let root = desktop.setup().roots[screen].root;
        let atom = |name: String| {
            let cookie = desktop.intern_atom(false, name.as_bytes()).expect("asked");
            cookie.reply().expect("interned").atom
        };
        let selection = atom(format!("_XSETTINGS_S{screen}"));
        let settings = atom("_XSETTINGS_SETTINGS".to_owned());
        let announced = atom("MANAGER".to_owned());
        let owned = desktop.get_selection_owner(selection).expect("asked");
        if owned.reply().expect("answered").owner != x11rb::NONE {
            eprintln!("a desktop's settings manager runs: nothing to run");
            return;
        }
        let publish = |manager: u32, interval: i32| {
            // Little-endian, serial 1, one setting: an integer.
            let mut bytes = vec![0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 19, 0];
            bytes.extend(b"Net/DoubleClickTime\0");
            bytes.extend([1, 0, 0, 0]);
            bytes.extend(interval.to_le_bytes());
            let cookie = desktop
                .change_property8(PropMode::REPLACE, manager, settings, settings, &bytes)
                .expect("sent");
            cookie.check().expect("published");
        };
        // A manager of `interval`, which takes the selection and says so.
        let manager = |interval: i32| {
            let window = desktop.generate_id().expect("an id");
            let look = CreateWindowAux::new();
            let class = WindowClass::INPUT_ONLY;
            desktop
                .create_window(0, window, root, 0, 0, 1, 1, 0, class, 0, &look)
                .expect("sent");
            publish(window, interval);
            desktop
                .set_selection_owner(window, selection, x11rb::CURRENT_TIME)
                .expect("sent");
            let message =
                ClientMessageEvent::new(32, root, announced, [0, selection, window, 0, 0]);
            desktop
                .send_event(false, root, EventMask::STRUCTURE_NOTIFY, message)
                .expect("sent")
                .check()
                .expect("announced");
            window
        };

        let first = manager(250);
        let platform = crate::X11Platform::try_new().expect("the server that answered");
        let owner = platform.owner();
        let (window, _) = hidden_window(&platform);
        let x11 = (&*window as &dyn std::any::Any)
            .downcast_ref::<crate::window::linux::x11::X11Window>()
            .expect("the X11 platform opens X11 windows");
        let portal: Arc<dyn LinuxPreferences> =
            Arc::new(crate::owner::linux::testing::DoubleClickDesktop::new(700));
        owner.portal.set(Some(&portal));
        // Every event the desktop has caused is heard in one turn; what the title bar and
        // the preferences say then, in milliseconds. The portal's preferences name nothing.
        let turn = || {
            let xcb = owner.connection.xcb();
            xcb.sync().expect("the connection holds");
            let next = || xcb.poll_for_event().expect("the connection holds");
            let events: Vec<_> = std::iter::from_fn(next).collect();
            owner.hear_all(&events);
            owner.deliver_preferences();
            let read = <X11Loop as host::Preferences<X11Loop>>::sample(owner);
            let read = read.expect("the portal runs");
            (
                x11.double_click().as_millis(),
                read.gestures()
                    .double_click_interval()
                    .map(|interval| interval.as_millis()),
            )
        };
        assert_eq!(turn(), (250, Some(250)), "a manager that ran first");

        // The application reads its preferences again on the wake.
        let rung = || {
            let mut count = [0_u8; 8];
            rustix::io::read(owner.doorbell.0.as_fd(), &mut count).is_ok()
        };
        owner.signal.start().expect("the owner takes work");
        owner.signal.register_in(&owner.turn, Box::new(|| {}));
        while rung() {}
        for refused in [0, i32::MAX] {
            publish(first, refused);
            assert_eq!(turn(), (250, Some(250)), "{refused} ms is refused");
        }
        assert!(!rung(), "nothing changed");
        publish(first, 900);
        assert_eq!(turn(), (900, Some(900)), "its settings change");
        assert!(rung(), "the application is woken");

        let second = manager(300);
        assert_eq!(turn(), (300, Some(300)), "another takes its place");
        publish(first, 1_000);
        assert_eq!(turn(), (300, Some(300)), "the first one is heard no more");
        desktop.destroy_window(second).expect("sent");
        desktop.sync().expect("gone");
        assert_eq!(turn(), (700, None), "the manager goes");
    }

    /// A handler that applies a command while the turn's read announces the
    /// window's change has the command follow the window again inside the
    /// announcement; the turn's read then leaves the newer focus it told the
    /// accessibility bridge of in place, rather than putting back its own.
    /// Run on a display with no window manager (CI's), where `Activate`
    /// takes the focus at once.
    #[test]
    fn a_command_applied_during_the_announcement_keeps_the_focus_it_told() {
        use std::cell::RefCell;
        use std::rc::{Rc, Weak};

        use flui_platform::{WindowCommand, WindowOptions};
        use flui_testing::window_commands::AdmitAndApply as _;
        use flui_testing::window_handler::RecordingWindowHandler;
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};

        use crate::platform::Platform as _;

        let Ok(platform) = crate::X11Platform::try_new() else {
            eprintln!("no X server answers: nothing to run");
            return;
        };
        let owner = platform.owner();
        assert_no_window_manager(owner.connection.xcb());
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(WindowOptions::default(), handler.clone())
            .expect("an X11 window opens");
        let target = window.surface_target();
        let handle = target.window_handle().expect("an open window has a handle");
        let RawWindowHandle::Xcb(handle) = handle.as_raw() else {
            panic!("an X11 window hands out an XCB handle");
        };
        let xid = handle.window.get();
        owner.windows.read_stale();
        let x11 = (&*window as &dyn std::any::Any)
            .downcast_ref::<crate::window::linux::x11::X11Window>()
            .expect("the X11 platform opens X11 windows");
        assert!(
            !window.state().focus.is_focused(),
            "the window opens without the focus"
        );

        let held: Rc<RefCell<Weak<dyn crate::host_window::HostWindow>>> =
            Rc::new(RefCell::new(Rc::downgrade(&window)));
        let activated = Rc::new(std::cell::Cell::new(false));
        {
            let held = Rc::clone(&held);
            let activated = Rc::clone(&activated);
            handler.react_to_state_change(move || {
                if activated.replace(true) {
                    return;
                }
                if let Some(window) = held.borrow().upgrade() {
                    window
                        .admit_and_apply(WindowCommand::Activate)
                        .expect("the window takes the focus");
                }
            });
        }
        let xcb = owner.connection.xcb();
        xcb.configure_window(xid, &ConfigureWindowAux::new().x(53).y(29))
            .expect("request");
        xcb.get_input_focus()
            .expect("request")
            .reply()
            .expect("the server answers");
        owner.windows.event(&configured(xid));
        owner.windows.read_stale();

        assert!(activated.get(), "the handler ran during the announcement");
        let focused = window.state().focus.is_focused();
        assert!(focused, "the command gave the window the focus");
        assert_eq!(
            x11.told_focus(),
            focused,
            "the bridge was last told the focus the window has"
        );
    }

    /// A case that moves or focuses its window by its own requests runs on a
    /// display no window manager holds, as CI's is: under one, those requests
    /// are the manager's to decide. A manager owns the screen's `WM_S0`
    /// selection (ICCCM §2.8); finding one fails the case with that reason
    /// instead of a bare assertion later.
    fn assert_no_window_manager(connection: &impl x11rb::connection::Connection) {
        use x11rb::protocol::xproto::ConnectionExt as _;

        let owner = connection
            .intern_atom(false, b"WM_S0")
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|atom| connection.get_selection_owner(atom.atom).ok())
            .and_then(|cookie| cookie.reply().ok())
            .map_or(x11rb::NONE, |reply| reply.owner);
        assert_eq!(
            owner,
            x11rb::NONE,
            "a window manager runs on this display (it owns WM_S0): this case needs one \
             with none, as CI's `xvfb-run` display is"
        );
    }

    /// The server configured `window`: an event that may change its snapshot.
    fn configured(window: u32) -> Event {
        use x11rb::protocol::xproto::ConfigureNotifyEvent;

        Event::ConfigureNotify(ConfigureNotifyEvent {
            event: window,
            window,
            ..ConfigureNotifyEvent::default()
        })
    }

    /// Whatever an event of a turn runs, and however it fails, the events
    /// after it are heard and the failure goes on after the last: they are
    /// off the connection, and nothing else would hear them. Here the server
    /// refused a request, the loop reports it, and the `tracing` subscriber
    /// (the application's code) panics; the configure behind it still marks
    /// its window. On the X server `DISPLAY` names; passes as untested where
    /// none answers.
    #[test]
    fn a_failure_while_an_event_is_heard_leaves_the_rest_of_the_turn_heard() {
        use flui_foundation::panic::{FirstPanic, payload_text};
        use x11rb::protocol::ErrorKind;
        use x11rb::protocol::xproto::ConnectionExt as _;
        use x11rb::x11_utils::X11Error;

        /// A subscriber that fails at every diagnostic.
        struct FailsAtADiagnostic;

        impl tracing::Subscriber for FailsAtADiagnostic {
            fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
                true
            }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn event(&self, _: &tracing::Event<'_>) {
                panic!("the subscriber failed");
            }
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
        }

        let Ok(platform) = crate::X11Platform::try_new() else {
            eprintln!("no X server answers: nothing to run");
            return;
        };
        let owner = platform.owner();
        let xcb = owner.connection.xcb();
        let (_window, xid) = hidden_window(&platform);
        let sequence = || {
            let cookie = xcb.get_input_focus().expect("request");
            let sequence = cookie.sequence_number();
            cookie.reply().expect("the server answers");
            sequence
        };
        // What the window opened with is read.
        owner.windows.read_stale();

        let refused = Event::Error(X11Error {
            error_kind: ErrorKind::Window,
            error_code: 3,
            sequence: 1,
            bad_value: 0,
            minor_opcode: 0,
            major_opcode: 20,
            extension_name: None,
            request_name: None,
        });
        let mut failure = FirstPanic::new();
        tracing::subscriber::with_default(FailsAtADiagnostic, || {
            failure.contain(|| owner.hear_all(&[refused, configured(xid)]));
        });
        assert_eq!(
            failure.held().and_then(payload_text),
            Some("the subscriber failed"),
            "the failure goes on after the turn's events"
        );
        let before = sequence();
        owner.windows.read_stale();
        assert!(
            sequence() - before > 1,
            "the configure behind the failure marked its window, which reads itself"
        );
    }

    /// Two features that hear one peer's window (the window manager's that
    /// is also a transfer's requestor) each keep what they asked for: the
    /// table selects their union, and one feature letting go keeps the
    /// other's events. Read back as the server holds this connection's mask
    /// on the window, on the X server `DISPLAY` names; passes as untested
    /// where none answers.
    #[test]
    fn features_that_hear_one_peer_window_keep_each_others_events() {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{
            ConnectionExt as _, CreateWindowAux, EventMask, WindowClass,
        };
        use x11rb::rust_connection::RustConnection;

        use super::PeerInterest::{DropSource, Transfer, WindowManager};
        use super::{PeerHeard, PeerSelect};

        let Ok(platform) = crate::X11Platform::try_new() else {
            eprintln!("no X server answers: nothing to run");
            return;
        };
        let peers = &platform.owner().peers;
        assert!(
            std::rc::Rc::ptr_eq(peers, platform.owner().windows.peers()),
            "the loop and its drag hear peers through the windows' table"
        );
        let connection = peers.connection();
        let (peer, _) = RustConnection::connect(None).expect("a second connection");
        let window = peer.generate_id().expect("an id");
        peer.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            connection.root(),
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new(),
        )
        .expect("request");
        peer.flush().expect("flush");
        peer.get_input_focus()
            .expect("request")
            .reply()
            .expect("the server answers");
        let selected = || {
            connection
                .xcb()
                .get_window_attributes(window)
                .expect("request")
                .reply()
                .expect("the window's attributes")
                .your_event_mask
        };
        let structure = EventMask::STRUCTURE_NOTIFY;
        let transfer = EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY;
        let hear = |interest, mask| {
            let heard = peers.hear_peer(window, interest, mask);
            assert!(
                matches!(heard, PeerHeard::Heard),
                "a peer's window is selected: {heard:?}"
            );
        };
        let forget = |interest| {
            if let PeerSelect::Sent(sent) = peers.forget_peer(window, interest) {
                sent.expect("request").check().expect("the server selects");
            }
        };

        hear(WindowManager, structure);
        hear(Transfer, transfer);
        assert_eq!(selected(), transfer, "the union of both");
        forget(Transfer);
        assert_eq!(selected(), structure, "the window manager's events stay");
        hear(Transfer, transfer);
        forget(WindowManager);
        assert_eq!(selected(), transfer, "the transfer's events stay");
        forget(Transfer);
        assert_eq!(selected(), EventMask::NO_EVENT, "nothing once both let go");
        assert!(
            matches!(
                peers.hear_peer(connection.root(), Transfer, transfer),
                PeerHeard::NotAPeer
            ),
            "the root is no peer's"
        );

        // A window gone before it is heard takes what was asked of it: the
        // table keeps no entry a later window of the same id would inherit.
        hear(Transfer, transfer);
        peer.destroy_window(window).expect("request");
        peer.get_input_focus()
            .expect("request")
            .reply()
            .expect("the server answers");
        let gone = peers.hear_peer(window, DropSource, structure);
        assert!(matches!(gone, PeerHeard::Gone), "{gone:?}");
        assert!(
            matches!(peers.forget_peer(window, Transfer), PeerSelect::Unchanged),
            "no interest is left on a window that is gone"
        );
    }

    /// A command that reads its window anew publishes a revision nobody has
    /// been told of yet, and asks the loop for a turn: a command that then
    /// ends early (refused, failed, unwound) leaves the announcement to that
    /// turn, not to whatever else wakes the loop. Here the window was moved
    /// behind its back and the move heard, and a command reads it. On the X
    /// server `DISPLAY` names; passes as untested where none answers. It runs
    /// on a display no window manager holds, as CI's is: under one, the move
    /// is a request the manager decides, and nothing has moved when the
    /// command reads.
    #[test]
    fn a_command_that_reads_its_window_anew_asks_for_a_turn() {
        use flui_platform::WindowCommand;
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};

        let Ok(platform) = crate::X11Platform::try_new() else {
            eprintln!("no X server answers: nothing to run");
            return;
        };
        let owner = platform.owner();
        assert_no_window_manager(owner.connection.xcb());
        let (window, xid) = hidden_window(&platform);
        owner.windows.read_stale();
        let title = WindowCommand::SetTitle("read anew".to_owned())
            .admit(&window.state().capabilities)
            .expect("a window takes a title");

        let xcb = owner.connection.xcb();
        xcb.configure_window(xid, &ConfigureWindowAux::new().x(37).y(41))
            .expect("request");
        xcb.get_input_focus()
            .expect("request")
            .reply()
            .expect("the server answers");
        owner.windows.event(&configured(xid));
        let rung = || {
            let mut fds = [PollFd::new(&*owner.doorbell.0, PollFlags::IN)];
            let now = Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            poll(&mut fds, Some(&now)).expect("the doorbell can be polled") > 0
        };
        owner.doorbell.answer();
        assert!(!rung(), "nothing rang since the doorbell was answered");
        window.apply(title).expect("the window takes its title");
        assert!(rung(), "the read asked the loop for a turn");
    }

    /// A flood is served turn after turn with no sleep between: a turn that
    /// stopped at its cap left events the connection has already read, where
    /// `poll` cannot see them, and the step before the wait takes one of
    /// them instead of sleeping.
    #[test]
    fn a_flood_is_served_turn_after_turn_with_no_sleep_between() {
        let sent = u32::try_from(3 * MAX_TURN_EVENTS + 10).expect("the flood fits");
        let source = Wire::default();
        // Everything is read already: the socket is quiet.
        source.queued.borrow_mut().extend(0..sent);
        let mut found = None;
        let mut served = Vec::new();
        let mut events = Vec::with_capacity(MAX_TURN_EVENTS);
        let buffer = events.as_ptr();
        let mut turns = 0;
        loop {
            let Ok(()) = read_turn_events(&source, &mut found, &mut events);
            assert!(events.len() <= MAX_TURN_EVENTS, "{}", events.len());
            assert_eq!(events.as_ptr(), buffer, "the buffer the loop keeps");
            served.extend_from_slice(&events);
            turns += 1;
            let Ok(next) = before_wait(&source, || false);
            match next {
                BeforeWait::Event(event) => found = Some(event),
                BeforeWait::Frame => unreachable!("no window waits for a frame"),
                BeforeWait::Sleep => break,
            }
        }
        assert_eq!(
            served,
            (0..sent).collect::<Vec<_>>(),
            "every event, in order"
        );
        assert_eq!(turns, 4, "the loop slept only once nothing was left");
    }

    /// An event that may change a window's snapshot makes no request: the
    /// window asks the server for its state once, after the turn's events,
    /// however many of them named it, and a change of what the window
    /// manager supports is read once the same way. Counted in the requests
    /// the platform's connection makes, each of which takes the next
    /// sequence number, on the X server `DISPLAY` names; passes as untested
    /// where none answers.
    #[test]
    fn a_burst_of_state_events_reads_each_window_once() {
        use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceType, EnterEvent};
        use x11rb::protocol::xproto::{
            self, ConnectionExt as _, FocusInEvent, PropertyNotifyEvent,
        };

        let Ok(platform) = crate::X11Platform::try_new() else {
            eprintln!("no X server answers: nothing to run");
            return;
        };
        let owner = platform.owner();
        let xcb = owner.connection.xcb();
        let root = owner.connection.root();
        let (_first_window, first) = hidden_window(&platform);
        let (_second_window, second) = hidden_window(&platform);
        let atom = |name: &[u8]| {
            xcb.intern_atom(false, name)
                .expect("request")
                .reply()
                .expect("the atom")
                .atom
        };
        let active_window = atom(b"_NET_ACTIVE_WINDOW");
        let supported = atom(b"_NET_SUPPORTED");
        let net_wm_state = atom(b"_NET_WM_STATE");
        let property = |window: xproto::Window, atom: xproto::Atom| {
            Event::PropertyNotify(PropertyNotifyEvent {
                window,
                atom,
                ..PropertyNotifyEvent::default()
            })
        };
        let focused = |window: xproto::Window| {
            Event::FocusIn(FocusInEvent {
                event: window,
                ..FocusInEvent::default()
            })
        };
        // The pointer crossing a window's edge: a master pointer's crossing,
        // from a device attached to it. The input reports the hover, which
        // is part of the window's snapshot.
        let devices = xcb
            .xinput_xi_query_device(xinput::Device::ALL)
            .expect("request")
            .reply()
            .expect("the devices")
            .infos;
        let master = devices
            .iter()
            .find(|device| device.type_ == DeviceType::MASTER_POINTER)
            .expect("a master pointer")
            .deviceid;
        let attached = devices
            .iter()
            .find(|device| device.type_ == DeviceType::SLAVE_POINTER && device.attachment == master)
            .expect("a device attached to the master pointer")
            .deviceid;
        let crossed = |window: xproto::Window, entered: bool| {
            let crossing = EnterEvent {
                event: window,
                deviceid: master,
                sourceid: attached,
                ..EnterEvent::default()
            };
            if entered {
                Event::XinputEnter(crossing)
            } else {
                Event::XinputLeave(crossing)
            }
        };
        // Each event goes to who hears it: a crossing to the input, the rest
        // to the windows.
        let hear = |event: &Event| match event {
            Event::XinputEnter(_) | Event::XinputLeave(_) => {
                owner.input.event(event);
            }
            _ => owner.windows.event(event),
        };
        let probes = Cell::new(0);
        // The requests made so far, these probes aside.
        let requests_made = || {
            let cookie = xcb.get_input_focus().expect("request");
            let sequence = cookie.sequence_number();
            cookie.reply().expect("the server answers");
            probes.set(probes.get() + 1);
            sequence - probes.get()
        };
        // What the windows opened with is read.
        owner.windows.read_stale();

        // One window's read, and the read of what the window manager
        // supports, each measured on its own.
        let before = requests_made();
        owner.windows.event(&configured(first));
        owner.windows.read_stale();
        let one_window = requests_made() - before;
        assert!(one_window > 0, "a marked window reads itself");
        let before = requests_made();
        owner.windows.event(&property(root, supported));
        owner.windows.read_stale();
        let support = requests_made() - before - 2 * one_window;
        assert!(support > 0, "a change of the support is read");

        // (case, the events of a turn, the windows read, whether the support
        //  is read)
        let table: [(&str, Vec<Event>, u64, u64); 6] = [
            ("nothing", vec![], 0, 0),
            (
                "the pointer crossing a window's edge a thousand times",
                [crossed(first, true), crossed(first, false)]
                    .into_iter()
                    .cycle()
                    .take(1_000)
                    .collect(),
                1,
                0,
            ),
            (
                "a burst of one window's events",
                [
                    configured(first),
                    focused(first),
                    property(first, net_wm_state),
                ]
                .into_iter()
                .cycle()
                .take(1_000)
                .collect(),
                1,
                0,
            ),
            (
                "both windows' events",
                [configured(first), configured(second)]
                    .into_iter()
                    .cycle()
                    .take(1_000)
                    .collect(),
                2,
                0,
            ),
            (
                "the active window changing a thousand times",
                vec![property(root, active_window); 1_000],
                2,
                0,
            ),
            (
                "the support changing a thousand times",
                vec![property(root, supported); 1_000],
                2,
                1,
            ),
        ];
        for (case, events, windows, support_reads) in table {
            let before = requests_made();
            events.iter().for_each(hear);
            assert_eq!(requests_made(), before, "{case}: an event reads nothing");
            owner.windows.read_stale();
            assert_eq!(
                requests_made() - before,
                windows * one_window + support_reads * support,
                "{case}: read once the events are heard"
            );
            owner.windows.read_stale();
            assert_eq!(
                requests_made() - before,
                windows * one_window + support_reads * support,
                "{case}: nothing is left to read"
            );
        }
    }

    /// A server that sends without end has a turn take [`MAX_TURN_EVENTS`]
    /// events, the one the last wait found first, and leaves the rest with
    /// the connection for the turns after: the frames, the owner turn and the
    /// deadlines come between.
    #[test]
    fn a_turn_takes_a_bounded_number_of_events() {
        /// A case, the event the last wait found, how many events the
        /// connection has, the first and last event taken, how many are left.
        type Row = (&'static str, Option<u32>, u32, Option<(u32, u32)>, usize);

        let cap = u32::try_from(MAX_TURN_EVENTS).expect("the cap fits");
        let table: [Row; 5] = [
            ("nothing", None, 0, None, 0),
            ("the event the wait found", Some(7), 0, Some((7, 7)), 0),
            ("a few", None, 3, Some((0, 2)), 0),
            (
                "a flood",
                None,
                10_000,
                Some((0, cap - 1)),
                10_000 - MAX_TURN_EVENTS,
            ),
            (
                "a flood behind the event the wait found",
                Some(77_777),
                10_000,
                Some((77_777, cap - 2)),
                10_001 - MAX_TURN_EVENTS,
            ),
        ];
        for (case, found, sent, ends, left) in table {
            let source = Wire::default();
            source.queued.borrow_mut().extend(0..sent);
            let mut queued = found;
            let mut events = vec![u32::MAX; 3];
            let Ok(()) = read_turn_events(&source, &mut queued, &mut events);
            assert_eq!(
                events.first().copied().zip(events.last().copied()),
                ends,
                "{case}"
            );
            assert!(events.len() <= MAX_TURN_EVENTS, "{case}: {}", events.len());
            assert_eq!(queued, None, "{case}: the wait's event is taken");
            assert_eq!(source.queued.borrow().len(), left, "{case}: left");
        }
    }

    /// A motion of device `device`, from `source`, over `window`, at `x`.
    fn motion(window: u32, device: u16, source: u16, x: i32) -> Event {
        Event::XinputMotion(ButtonPressEvent {
            event: window,
            deviceid: device,
            sourceid: source,
            event_x: x << 16,
            ..ButtonPressEvent::default()
        })
    }

    /// A press over `window`.
    fn press(window: u32) -> Event {
        Event::XinputButtonPress(ButtonPressEvent {
            event: window,
            deviceid: 2,
            sourceid: 9,
            ..ButtonPressEvent::default()
        })
    }

    /// One pointer's motions over one window with nothing between them are
    /// one event, the last, which carries the earlier ones; anything between
    /// two motions keeps them apart, so every event is heard in its order.
    #[test]
    fn a_pointers_motions_fold_into_the_last() {
        /// An event as it is heard: where its motion is, `None` for a press,
        /// and where the motions it carries are.
        type Positions = (Option<i32>, Vec<i32>);

        let x = |event: &Event| match event {
            Event::XinputMotion(motion) => Some(motion.event_x >> 16),
            _ => None,
        };
        let at = |x| motion(1, 2, 9, x);
        // (case, the turn's events, each event as it is heard)
        let table: [(&str, Vec<Event>, Vec<Positions>); 7] = [
            ("nothing", vec![], vec![]),
            ("one motion", vec![at(1)], vec![(Some(1), vec![])]),
            (
                "a burst",
                vec![at(1), at(2), at(3)],
                vec![(Some(3), vec![1, 2])],
            ),
            (
                "a press between two bursts",
                vec![at(1), at(2), press(1), at(3), at(4)],
                vec![(Some(2), vec![1]), (None, vec![]), (Some(4), vec![3])],
            ),
            (
                "another window",
                vec![at(1), motion(5, 2, 9, 2)],
                vec![(Some(1), vec![]), (Some(2), vec![])],
            ),
            (
                "another master pointer",
                vec![at(1), motion(1, 12, 9, 2)],
                vec![(Some(1), vec![]), (Some(2), vec![])],
            ),
            (
                "another device of the same master",
                vec![at(1), motion(1, 2, 11, 2)],
                vec![(Some(1), vec![]), (Some(2), vec![])],
            ),
        ];
        for (case, events, expected) in table {
            let heard: Vec<Positions> = heard_events(&events)
                .map(|heard| {
                    let passed = heard.passed().iter().filter_map(x).collect();
                    (x(heard.event()), passed)
                })
                .collect();
            assert_eq!(heard, expected, "{case}");
        }
    }

    /// A connection with events on the wire, which a flush reads into the
    /// queue, as libxcb's does.
    #[derive(Default)]
    struct Wire {
        unread: RefCell<Vec<u32>>,
        queued: RefCell<VecDeque<u32>>,
        flushes: Cell<usize>,
    }

    impl WaitSource for Wire {
        type Event = u32;
        type Error = !;

        fn send(&self) -> Result<(), Self::Error> {
            self.flushes.set(self.flushes.get() + 1);
            self.queued
                .borrow_mut()
                .extend(self.unread.borrow_mut().drain(..));
            Ok(())
        }

        fn take_event(&self) -> Result<Option<u32>, Self::Error> {
            Ok(self.queued.borrow_mut().pop_front())
        }
    }

    /// An event the last flush read is delivered, not slept on: `poll` sees
    /// only the socket, which the flush emptied.
    #[test]
    fn an_event_the_flush_reads_keeps_the_loop_awake() {
        /// A case, the events on the wire, those queued, whether a frame is
        /// wanted, and the outcome.
        type Row = (
            &'static str,
            &'static [u32],
            &'static [u32],
            bool,
            BeforeWait<u32>,
        );

        let table: [Row; 5] = [
            ("read by the flush", &[7], &[], false, BeforeWait::Event(7)),
            ("already queued", &[], &[5], false, BeforeWait::Event(5)),
            (
                "queued before the wire",
                &[7],
                &[5],
                false,
                BeforeWait::Event(5),
            ),
            ("a frame is owed", &[], &[], true, BeforeWait::Frame),
            ("nothing", &[], &[], false, BeforeWait::Sleep),
        ];
        for (case, wire, queued, frame, expected) in table {
            let source = Wire::default();
            source.unread.borrow_mut().extend_from_slice(wire);
            source.queued.borrow_mut().extend(queued.iter().copied());
            let Ok(outcome) = before_wait(&source, || frame);
            assert_eq!(outcome, expected, "{case}");
            assert_eq!(source.flushes.get(), 1, "{case}: one flush");
        }
    }
}
