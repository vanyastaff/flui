//! A Wayland compositor a test scripts: it speaks the wire protocol over a
//! socket of its own to an unmodified Wayland host, and does on demand what
//! no installed compositor does: a seat older than `repeat_info`, a
//! `configure_bounds`, a scale change while the host runs, a fractional scale
//! no screen has, a toplevel it never configures, a frame callback it never
//! answers, an output that goes with no `leave`, a burst of configures, a
//! touchpad's pinch, swipe and hold on a gestures global of the version a test
//! picks, touches on a seat that offers them, a pen on a tablet it offers
//! (sent only while the client holds the pen's tablet, as wlroots does), a
//! screen whose refreshes it says the times of, a connection it closes in the
//! middle of a request.
//!
//! It runs on a thread of its own. A test connects the host to
//! [`ScriptedCompositor::socket`] (`WaylandPlatform::try_new_at`), plays it
//! [`Step`]s, and reads back what the host asked of it ([`ClientActivity`]). Steps are
//! carried out in the order played, at the compositor's next turn, which comes
//! as soon as they are played.
//!
//! What it offers is an [`Offer`]: the globals and their versions, chosen per
//! test. It enforces these rules of the protocol, and no others, answering a
//! client that breaks one with the protocol error that ends the connection,
//! as a strict compositor does:
//!
//! - `xdg_surface.invalid_serial`: an `ack_configure` of a serial it never
//!   sent the surface, or of one older than a serial already acknowledged;
//! - `xdg_surface.unconfigured_buffer`: a buffer of a toplevel or a popup committed before
//!   its first configure is acknowledged;
//! - `invalid_popup_parent` and `invalid_positioner`, posted on the popup: one of a parent that is
//!   not mapped, or placed with no size or no anchor rectangle;
//! - `wl_surface.invalid_scale`: a buffer scale below one;
//! - `wl_surface.invalid_size`: a buffer whose sides its buffer scale does
//!   not divide, with no viewport destination to size the surface;
//! - `wl_pointer.role`: a cursor set on a surface that is a toplevel;
//! - `xdg_toplevel_icon_v1.invalid_buffer`: an icon's buffer that is no
//!   square;
//! - `xdg_toplevel_icon_v1.immutable`: a buffer added to an icon a toplevel
//!   was given;
//! - `xdg_toplevel_icon_v1.no_buffer`: a buffer destroyed before the icon
//!   it was added to.
//!
//! It draws nothing; a committed buffer is held until the next one replaces
//! it, and then released.

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use wayland_protocols::wp::fractional_scale::v1::server::wp_fractional_scale_manager_v1::{
    self, WpFractionalScaleManagerV1,
};
use wayland_protocols::wp::fractional_scale::v1::server::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::idle_inhibit::zv1::server::zwp_idle_inhibit_manager_v1::{
    self, ZwpIdleInhibitManagerV1,
};
use wayland_protocols::wp::idle_inhibit::zv1::server::zwp_idle_inhibitor_v1::{
    self, ZwpIdleInhibitorV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::server::zwp_pointer_gesture_hold_v1::{
    self, ZwpPointerGestureHoldV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::server::zwp_pointer_gesture_pinch_v1::{
    self, ZwpPointerGesturePinchV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::server::zwp_pointer_gesture_swipe_v1::{
    self, ZwpPointerGestureSwipeV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::server::zwp_pointer_gestures_v1::{
    self, ZwpPointerGesturesV1,
};
use wayland_protocols::wp::presentation_time::server::wp_presentation::WpPresentation;
use wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::WpPresentationFeedback;
use wayland_protocols::wp::tablet::zv2::server::zwp_tablet_manager_v2::{self, ZwpTabletManagerV2};
use wayland_protocols::wp::tablet::zv2::server::zwp_tablet_seat_v2::{self, ZwpTabletSeatV2};
use wayland_protocols::wp::tablet::zv2::server::zwp_tablet_tool_v2::{self, ZwpTabletToolV2};
use wayland_protocols::wp::tablet::zv2::server::zwp_tablet_v2::{self, ZwpTabletV2};
use wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use wayland_protocols::wp::viewporter::server::wp_viewport::{self, WpViewport};
use wayland_protocols::wp::viewporter::server::wp_viewporter::{self, WpViewporter};
use wayland_protocols::xdg::activation::v1::server::xdg_activation_token_v1::{
    self, XdgActivationTokenV1,
};
use wayland_protocols::xdg::activation::v1::server::xdg_activation_v1::{self, XdgActivationV1};
use wayland_protocols::xdg::decoration::zv1::server::zxdg_decoration_manager_v1::{
    self, ZxdgDecorationManagerV1,
};
use wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::{
    self, ZxdgToplevelDecorationV1,
};
use wayland_protocols::xdg::foreign::zv2::server::zxdg_exported_v2::{self, ZxdgExportedV2};
use wayland_protocols::xdg::foreign::zv2::server::zxdg_exporter_v2::{self, ZxdgExporterV2};
use wayland_protocols::xdg::shell::server::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::server::xdg_toplevel::{self, XdgToplevel};
use wayland_protocols::xdg::shell::server::xdg_wm_base::{self, XdgWmBase};
use wayland_protocols::xdg::system_bell::v1::server::xdg_system_bell_v1::{self, XdgSystemBellV1};
use wayland_protocols::xdg::toplevel_icon::v1::server::xdg_toplevel_icon_manager_v1::{
    self, XdgToplevelIconManagerV1,
};
use wayland_protocols::xdg::toplevel_icon::v1::server::xdg_toplevel_icon_v1::{
    self, XdgToplevelIconV1,
};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason, GlobalId};
use wayland_server::protocol::wl_buffer::{self, WlBuffer};
use wayland_server::protocol::wl_callback::WlCallback;
use wayland_server::protocol::wl_compositor::{self, WlCompositor};
use wayland_server::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_server::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_server::protocol::wl_output::{self, WlOutput};
use wayland_server::protocol::wl_pointer::{self, WlPointer};
use wayland_server::protocol::wl_seat::{self, WlSeat};
use wayland_server::protocol::wl_shm::{self, WlShm};
use wayland_server::protocol::wl_shm_pool::{self, WlShmPool};
use wayland_server::protocol::wl_surface::{self, WlSurface};
use wayland_server::protocol::wl_touch::{self, WlTouch};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New,
    Resource,
};

mod drag;
mod popup;
mod screen;
mod text_input;

pub use popup::{AskedPlace, AskedPopup, Ended};
use popup::{Place, Popup, Region};
use screen::{Commit, Screen};
pub use screen::{DisplayedBuffer, Refreshes};

/// A state a toplevel configure names (`xdg_toplevel.state`). The kit's own
/// type, so a test names no type of the Wayland protocol crate (ADR-0089).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToplevelState {
    /// `maximized`.
    Maximized,
    /// `fullscreen`.
    Fullscreen,
    /// `resizing`: an interactive resize is under way.
    Resizing,
    /// `activated`: the window has the seat's focus.
    Activated,
    /// `tiled_left`.
    TiledLeft,
    /// `tiled_right`.
    TiledRight,
    /// `tiled_top`.
    TiledTop,
    /// `tiled_bottom`.
    TiledBottom,
    /// `suspended`: the compositor does not show the window (xdg-shell 6).
    Suspended,
}

impl ToplevelState {
    /// The state as the protocol spells it.
    const fn protocol(self) -> xdg_toplevel::State {
        match self {
            Self::Maximized => xdg_toplevel::State::Maximized,
            Self::Fullscreen => xdg_toplevel::State::Fullscreen,
            Self::Resizing => xdg_toplevel::State::Resizing,
            Self::Activated => xdg_toplevel::State::Activated,
            Self::TiledLeft => xdg_toplevel::State::TiledLeft,
            Self::TiledRight => xdg_toplevel::State::TiledRight,
            Self::TiledTop => xdg_toplevel::State::TiledTop,
            Self::TiledBottom => xdg_toplevel::State::TiledBottom,
            Self::Suspended => xdg_toplevel::State::Suspended,
        }
    }
}

/// The keymap the seat's keyboard shares: one key, `a` (evdev 30), spelled out
/// in full so it compiles on any xkeyboard-config.
const KEYMAP: &[u8] = b"xkb_keymap {
xkb_keycodes \"flui\" { minimum = 8; maximum = 255; <AC01> = 38; };
xkb_types \"flui\" { type \"ONE_LEVEL\" { modifiers = none; level_name[Level1] = \"Any\"; }; };
xkb_compatibility \"flui\" { };
xkb_symbols \"flui\" { name[Group1] = \"FLUI\"; key <AC01> { type = \"ONE_LEVEL\", [ a ] }; };
};
\0";

/// The evdev code of the keymap's one key, `a`.
pub const KEY_A: u32 = 30;

/// How long the compositor's thread waits for a client, a step or its end
/// before it looks again.
const TURN: Duration = Duration::from_millis(50);

/// One output the compositor announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutputOffer {
    /// Its mode, in pixels.
    pub size: (i32, i32),
    /// Its whole scale (`wl_output.scale`).
    pub scale: i32,
}

impl OutputOffer {
    /// An output of `width` by `height` pixels at `scale`.
    #[must_use]
    pub const fn new(width: i32, height: i32, scale: i32) -> Self {
        Self {
            size: (width, height),
            scale,
        }
    }
}

/// What the compositor offers: its globals and their versions. The
/// default is a current desktop compositor's floor with no seat:
/// `wl_compositor` 6, `xdg_wm_base` 6, `wl_shm`, `wp_viewporter`, and one
/// output of 1920 by 1080 at scale 1.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Offer {
    compositor: u32,
    shell: u32,
    seat: Option<u32>,
    touch: bool,
    gestures: Option<u32>,
    viewporter: bool,
    fractional_scale: bool,
    outputs: Vec<OutputOffer>,
    first: Option<Configure>,
    withhold_frame_callbacks: bool,
    hang_up: Option<HangUp>,
    exporter: bool,
    frames: bool,
    activation: bool,
    tablet: bool,
    icon_sizes: Option<Vec<i32>>,
    idle_inhibit: bool,
    bell: bool,
    text_input: bool,
    drags: bool,
    refreshes: Option<Refreshes>,
}

impl Default for Offer {
    fn default() -> Self {
        Self {
            compositor: 6,
            shell: 6,
            seat: None,
            touch: false,
            gestures: None,
            viewporter: true,
            fractional_scale: false,
            outputs: vec![OutputOffer::new(1920, 1080, 1)],
            first: Some(Configure::default().state(ToplevelState::Activated)),
            withhold_frame_callbacks: false,
            hang_up: None,
            exporter: false,
            frames: false,
            activation: false,
            tablet: false,
            icon_sizes: None,
            idle_inhibit: false,
            bell: false,
            text_input: false,
            drags: false,
            refreshes: None,
        }
    }
}

impl Offer {
    /// `wl_compositor` at `version` (1 to 6): below 6 a surface is told no
    /// preferred scale, below 4 it has no `damage_buffer`.
    #[must_use]
    pub fn compositor(mut self, version: u32) -> Self {
        self.compositor = version.clamp(1, 6);
        self
    }

    /// `xdg_wm_base` at `version` (1 to 6): from 4 a toplevel is told
    /// `configure_bounds`, from 5 its window manager's capabilities.
    #[must_use]
    pub fn shell(mut self, version: u32) -> Self {
        self.shell = version.clamp(1, 6);
        self
    }

    /// A seat with a pointer and a keyboard, at `version` (1 to 9): below 4
    /// its keyboard is told no `repeat_info`.
    #[must_use]
    pub fn seat(mut self, version: u32) -> Self {
        self.seat = Some(version.clamp(1, 9));
        self
    }

    /// The seat [`Offer::seat`] offers has a touchscreen too (`wl_seat`
    /// capability `touch`), whose contacts [`Step::TouchDown`] and the steps
    /// after it play; without a seat it changes nothing.
    #[must_use]
    pub fn touch(mut self) -> Self {
        self.touch = true;
        self
    }

    /// Offer `zwp_pointer_gestures_v1` at `version` (1 to 3): every version
    /// has the pinch and the swipe, version 3 the hold
    /// ([`Step::PinchBegin`], [`Step::SwipeBegin`], [`Step::HoldBegin`]).
    #[must_use]
    pub fn pointer_gestures(mut self, version: u32) -> Self {
        self.gestures = Some(version.clamp(1, 3));
        self
    }

    /// Offer `wp_viewporter`, or not.
    #[must_use]
    pub fn viewporter(mut self, offered: bool) -> Self {
        self.viewporter = offered;
        self
    }

    /// Offer `wp_fractional_scale_manager_v1`, whose scales
    /// [`Step::PreferFractionalScale`] sends.
    #[must_use]
    pub fn fractional_scale(mut self) -> Self {
        self.fractional_scale = true;
        self
    }

    /// The outputs announced, in order; a [`Step`] names one by its place.
    #[must_use]
    pub fn outputs(mut self, outputs: impl IntoIterator<Item = OutputOffer>) -> Self {
        self.outputs = outputs.into_iter().collect();
        self
    }

    /// The configure a toplevel's first commit is answered with; `None`
    /// answers it with none, so the toplevel waits for one a [`Step`] sends.
    #[must_use]
    pub fn first_configure(mut self, configure: Option<Configure>) -> Self {
        self.first = configure;
        self
    }

    /// Hold back every frame callback from the start, as a compositor does
    /// for a surface it does not draw ([`Step::WithholdFrameCallbacks`]).
    #[must_use]
    pub fn withhold_frame_callbacks(mut self) -> Self {
        self.withhold_frame_callbacks = true;
        self
    }

    /// Show the toplevel on a screen that refreshes, and offer `wp_presentation`, which says
    /// when: a commit's frame callback is answered as the screen takes it, a commit that
    /// another replaced before that is never seen, and [`ClientActivity::displayed_buffers`] lists
    /// those that were. Without it every callback is answered at once.
    #[must_use]
    pub fn refreshes(mut self, refreshes: Refreshes) -> Self {
        self.refreshes = Some(refreshes);
        self
    }

    /// Close the client's connection at `moment`, with no error.
    #[must_use]
    pub fn hang_up(mut self, moment: HangUp) -> Self {
        self.hang_up = Some(moment);
        self
    }

    /// Offer `zxdg_exporter_v2` (`xdg-foreign`): each export is handed the
    /// handle `flui-export-<n>`, counting from 1, and [`ClientActivity::exported`]
    /// lists those still alive.
    #[must_use]
    pub fn exporter(mut self) -> Self {
        self.exporter = true;
        self
    }

    /// Offer `zxdg_decoration_manager_v1` (`xdg-decoration`): a toplevel gets the
    /// frame it asks for, and [`AskedToplevel::framed`] says which.
    #[must_use]
    pub fn frames(mut self) -> Self {
        self.frames = true;
        self
    }

    /// Offer `xdg_activation_v1`: every token is granted, and
    /// [`ClientActivity::activations`] says what each one handed back named.
    #[must_use]
    pub fn activation(mut self) -> Self {
        self.activation = true;
        self
    }

    /// Offer `xdg_toplevel_icon_manager_v1`, which prefers icons of these
    /// `sizes`, in logical pixels, or none in particular;
    /// [`ClientActivity::icon`] is what a toplevel shows.
    #[must_use]
    pub fn toplevel_icons(mut self, sizes: impl IntoIterator<Item = i32>) -> Self {
        self.icon_sizes = Some(sizes.into_iter().collect());
        self
    }

    /// Offer `wl_data_device_manager`: [`Step::DragEnter`] brings another client's drag.
    #[must_use]
    pub fn drags(mut self) -> Self {
        self.drags = true;
        self
    }

    /// Offer `zwp_text_input_manager_v3`: [`ClientActivity::carets`] is where its client's carets
    /// are.
    #[must_use]
    pub fn text_input(mut self) -> Self {
        self.text_input = true;
        self
    }

    /// Offer `xdg_system_bell_v1`: [`ClientActivity::bells`] counts its rings.
    #[must_use]
    pub fn bell(mut self) -> Self {
        self.bell = true;
        self
    }

    /// Offer `zwp_idle_inhibit_manager_v1`: [`ClientActivity::inhibitors`] counts what
    /// keeps the toplevel's output from idling.
    #[must_use]
    pub fn idle_inhibit(mut self) -> Self {
        self.idle_inhibit = true;
        self
    }

    /// Offer `zwp_tablet_manager_v2`: each tablet seat a client asks for
    /// is told one tablet and one pen on it, a tool of type `pen` with
    /// pressure and tilt, which [`Step::PenIn`] and the steps after it play.
    #[must_use]
    pub fn tablet(mut self) -> Self {
        self.tablet = true;
        self
    }
}

/// A request in the middle of which the compositor closes the connection,
/// answering nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HangUp {
    /// The client asks for an `xdg_toplevel`: in the middle of opening a
    /// window, before its first configure.
    OnToplevel,
    /// The client commits its toplevel's first buffer: in the middle of its
    /// first frame.
    OnFirstFrame,
}

/// A toplevel configure: the size, the states and the bounds before it.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Configure {
    size: (i32, i32),
    states: Vec<ToplevelState>,
    bounds: Option<(i32, i32)>,
}

impl Configure {
    /// The size, in logical pixels; `0` on an axis leaves it to the window.
    #[must_use]
    pub fn size(mut self, width: i32, height: i32) -> Self {
        self.size = (width, height);
        self
    }

    /// Add `state` to the states.
    #[must_use]
    pub fn state(mut self, state: ToplevelState) -> Self {
        self.states.push(state);
        self
    }

    /// Send `configure_bounds` of `width` by `height` first (`xdg_wm_base`
    /// version 4 and later).
    #[must_use]
    pub fn bounds(mut self, width: i32, height: i32) -> Self {
        self.bounds = Some((width, height));
        self
    }
}

/// One thing the compositor does when a test plays it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Step {
    /// Configure the last toplevel the client made.
    Configure(Configure),
    /// Ask the client to close the toplevel (`xdg_toplevel.close`).
    CloseToplevel,
    /// Say where a popup is, in the toplevel's window geometry, answering its last request for
    /// another place. The compositor configures no popup by itself.
    ConfigurePopup {
        /// The popup ([`AskedPopup::number`]).
        popup: u32,
        /// Its corner and its size, in logical pixels.
        placed: (i32, i32, i32, i32),
    },
    /// Take away the popup of this number (`xdg_popup.popup_done`).
    DismissPopup(u32),
    /// The seat's pointer leaves the surface it is on and enters that of a popup at this point.
    PointerEnterPopup {
        /// The popup ([`AskedPopup::number`]).
        popup: u32,
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The primary button of the seat's pointer goes down or up.
    PointerButton {
        /// Down or up.
        down: bool,
    },
    /// Prefer this whole scale for the toplevel's surface
    /// (`wl_surface.preferred_buffer_scale`, `wl_compositor` version 6).
    PreferBufferScale(i32),
    /// The toplevel's surface enters the output at this place of the offer.
    Enter(usize),
    /// The toplevel's surface leaves the output at this place of the offer.
    Leave(usize),
    /// Remove the output at this place of the offer, with no `leave` to the
    /// surfaces on it.
    RemoveOutput(usize),
    /// Remove the seat ([`Offer::seat`]), with no `leave` to what its pointer, keyboard or drag
    /// is on.
    RemoveSeat,
    /// The seat's pointer enters the toplevel's surface at this point.
    PointerEnter {
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The seat's keyboard enters the toplevel's surface.
    KeyboardEnter,
    /// The modifiers the seat's keyboard holds down are these, as an XKB mask, whichever surface
    /// it is on, or none.
    Modifiers(u32),
    /// The seat's keyboard moves from the toplevel's surface to a popup's, as it does when one
    /// grabs.
    KeyboardEnterPopup {
        /// The popup ([`AskedPopup::number`]).
        popup: u32,
    },
    /// A drag of another client, which offers text to be copied, leaves the surface it is over and
    /// enters another at this point.
    DragEnter {
        /// The popup it enters ([`AskedPopup::number`]); `None` for the toplevel's surface.
        popup: Option<u32>,
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The drag moves to this point of the surface it is over.
    DragMotion {
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The drag leaves the surface it is over.
    DragLeave,
    /// The seat's text input enters a popup's surface.
    TextInputEnterPopup {
        /// The popup ([`AskedPopup::number`]).
        popup: u32,
    },
    /// The input method writes this into what the seat's text input is in.
    InputMethodWrites(&'static str),
    /// A key of the seat's keyboard, by evdev code, goes down or up.
    Key {
        /// The evdev code ([`KEY_A`] is the keymap's one key).
        code: u32,
        /// Down or up.
        down: bool,
    },
    /// Prefer this fractional scale, a numerator over 120, for the
    /// toplevel's surface (`wp_fractional_scale_v1.preferred_scale`): any
    /// number, zero and ones past any screen's included.
    PreferFractionalScale(u32),
    /// Hold back every frame callback from now (`true`), or answer those
    /// held and every later one (`false`).
    WithholdFrameCallbacks(bool),
    /// Close the client's connection now, with no error.
    HangUp,
    /// A swipe of `fingers` begins over the toplevel's surface, on every
    /// swipe object the client made.
    SwipeBegin {
        /// How many fingers swipe.
        fingers: u32,
    },
    /// The swiping fingers move by this much, in surface coordinates.
    SwipeUpdate {
        /// Horizontally.
        dx: f64,
        /// Vertically.
        dy: f64,
    },
    /// The swipe ends, or the compositor takes it back.
    SwipeEnd {
        /// Taken back rather than ended.
        cancelled: bool,
    },
    /// Fingers come to rest over the toplevel's surface, on every hold
    /// object the client made (none below version 3).
    HoldBegin {
        /// How many fingers rest.
        fingers: u32,
    },
    /// The resting fingers lift, or start another gesture.
    HoldEnd {
        /// Another gesture took them, rather than a lift.
        cancelled: bool,
    },
    /// A pinch of `fingers` begins over the toplevel's surface, on every
    /// pinch object the client made.
    PinchBegin {
        /// How many fingers pinch.
        fingers: u32,
    },
    /// The pinching fingers move: their centre by `dx`, `dy` in surface
    /// coordinates, their spread to `scale` of the spread at the begin, and
    /// they turn by `rotation` degrees clockwise since the last update.
    PinchUpdate {
        /// The centre's step, horizontally.
        dx: f64,
        /// The centre's step, vertically.
        dy: f64,
        /// The spread relative to the begin's.
        scale: f64,
        /// Degrees turned clockwise since the last update.
        rotation: f64,
    },
    /// The pinch ends, or the compositor takes it back.
    PinchEnd {
        /// Taken back rather than ended.
        cancelled: bool,
    },
    /// A touch point `id` goes down on the toplevel's surface at a logical
    /// point, on every touch object the client made. A frame follows each
    /// down, motion and up, as a compositor sends one per hardware report;
    /// a cancel takes none.
    TouchDown {
        /// The touch point's id, unique among the points down.
        id: i32,
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The touch point `id` moves to a logical point.
    TouchMotion {
        /// The touch point's id.
        id: i32,
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The touch point `id` lifts.
    TouchUp {
        /// The touch point's id.
        id: i32,
    },
    /// The compositor takes every touch point down back
    /// (`wl_touch.cancel`): a gesture of its own claimed them.
    TouchCancel,
    /// The pen comes into proximity of the toplevel's surface at a logical
    /// point, on every pen of the toplevel's client. A frame follows
    /// each pen step, as a compositor groups one hardware report.
    PenIn {
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
    },
    /// The pen moves to a logical point, with its pressure and tilt there.
    PenMotion {
        /// Logical x on the surface.
        x: f64,
        /// Logical y on the surface.
        y: f64,
        /// Pressure, 0 to 1 of the tool's range.
        pressure: f64,
        /// Tilt in degrees from the surface's normal, along x and along y.
        tilt: (f64, f64),
    },
    /// The pen's tip touches the tablet, at this pressure.
    PenDown {
        /// Pressure, 0 to 1 of the tool's range.
        pressure: f64,
    },
    /// The pen's tip lifts off the tablet, its pressure falling to 0.
    PenUp,
    /// The pen leaves proximity.
    PenOut,
    /// Every tablet a pen is on is removed (`zwp_tablet_v2.removed`) and a
    /// new one is announced on the same tablet seat, the pen now on it: a
    /// tablet unplugged and plugged back.
    TabletReplugged,
}

/// A protocol error the compositor posted to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PostedError {
    /// The interface of the object it was posted on.
    pub interface: &'static str,
    /// The error's code in that interface.
    pub code: u32,
    /// What the compositor said.
    pub message: String,
}

/// One buffer committed to a surface the client made its cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CursorImage {
    /// The buffer's size, in pixels.
    pub size: (i32, i32),
    /// The surface's buffer scale.
    pub scale: i32,
    /// The surface's viewport destination, in logical pixels, if it has one.
    pub destination: Option<(i32, i32)>,
}

/// One picture of the icon a toplevel was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct IconPicture {
    /// The buffer's side, in pixels.
    pub side: i32,
    /// The scale it is drawn for.
    pub scale: i32,
    /// Its first pixel, as `wl_shm`'s `argb8888` has it: premultiplied, the
    /// alpha in the top byte.
    pub first_pixel: u32,
}

/// What the client asked of a toplevel it made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedToplevel {
    /// Its last title.
    pub title: Option<String>,
    /// Its application id.
    pub app_id: Option<String>,
    /// Its last smallest size, zero on an axis with none.
    pub min_size: (i32, i32),
    /// Its last largest size, zero on an axis with none.
    pub max_size: (i32, i32),
    /// Whether it last asked to be maximized.
    pub maximized: bool,
    /// Whether it last asked to be fullscreen.
    pub fullscreen: bool,
    /// The place in the offer of the output it last asked to be fullscreen on;
    /// `None` where it left the choice to the compositor.
    pub fullscreen_on: Option<usize>,
    /// Whether it last asked the compositor to draw its frame; `None` where it
    /// asked nothing.
    pub framed: Option<bool>,
}

/// What the compositor heard from its client.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientActivity {
    /// How many connections are open now: the host's own, and its display
    /// source's while that one is open (a first read of the outputs closes
    /// again once it has them).
    pub clients: u32,
    /// How many connections ended.
    pub disconnects: u32,
    /// The protocol errors the compositor posted.
    pub errors: Vec<PostedError>,
    /// How many toplevels the client made.
    pub toplevels: u32,
    /// What it asked of the last one; `None` while it has destroyed that one.
    pub toplevel: Option<AskedToplevel>,
    /// The serials of the configures sent, in order.
    pub configures: Vec<u32>,
    /// The serials the client acknowledged, in order.
    pub acknowledged: Vec<u32>,
    /// How many commits of the toplevel's surface carried a new buffer.
    pub frames: u32,
    /// How many acknowledged configures took effect with a commit that
    /// attached no new buffer: the size changed under the buffer drawn before
    /// it.
    pub configures_without_frame: u32,
    /// The toplevel's last buffer, in pixels.
    pub buffer: Option<(i32, i32)>,
    /// How many frame callbacks the toplevel's surface asked for.
    pub frame_callbacks: u32,
    /// How many of them were held back and are still unanswered.
    pub withheld: u32,
    /// Every buffer committed to a cursor surface, in order.
    pub cursor: Vec<CursorImage>,
    /// The gestures global's version the client bound, if it bound it.
    pub gestures: Option<u32>,
    /// How many pinch objects the client made.
    pub pinches: u32,
    /// How many touch objects the client made.
    pub touches: u32,
    /// How many tablet seats the client asked for.
    pub tablet_seats: u32,
    /// How many tablets the client let go of (`zwp_tablet_v2.destroy`).
    pub tablets_released: u32,
    /// How many swipe objects the client made.
    pub swipes: u32,
    /// How many hold objects the client made.
    pub holds: u32,
    /// How many toplevels the client exported (`xdg-foreign`).
    pub exports: u32,
    /// How many toplevels named another open one as their parent
    /// (`xdg_toplevel.set_parent`), one that was mapped then.
    pub owned: u32,
    /// The handles of the exports the client has not destroyed yet, oldest
    /// first.
    pub exported: Vec<String>,
    /// Each token the client handed back with a surface to activate, in
    /// order: whether it named the input the request comes from. One that
    /// named none asks for the user's attention.
    pub activations: Vec<bool>,
    /// Those handed back that this compositor gave to another client.
    pub given_tokens: Vec<String>,
    /// The pictures of the icon the toplevel's last commit left it with, in
    /// the order they were added; none while it shows its desktop entry's.
    pub icon: Vec<IconPicture>,
    /// How many idle inhibitors the toplevel's surface has.
    pub inhibitors: u32,
    /// How often `xdg_system_bell_v1` was rung.
    pub bells: u32,
    /// The popups the client has now, in the order it made them.
    pub popups: Vec<AskedPopup>,
    /// The roles the client destroyed, in order.
    pub ended: Vec<Ended>,
    /// The serial of each press of the pointer's button, and of a key as it went down and up, in order.
    pub presses: Vec<u32>,
    /// Where each `zwp_text_input_v3.set_cursor_rectangle` put the caret, in order.
    pub carets: Vec<(i32, i32)>,
    /// The toplevel's buffers a screen that refreshes showed, in order
    /// ([`Offer::refreshes`]).
    pub displayed_buffers: Vec<DisplayedBuffer>,
}

/// What the test thread and the compositor's thread share.
#[derive(Debug, Default)]
struct Shared {
    client_activity: CrossThreadMutex<ClientActivity>,
}

impl Shared {
    fn note(&self, change: impl FnOnce(&mut ClientActivity)) {
        change(&mut self.client_activity.lock());
    }
}

/// A Wayland compositor on a thread of its own, at a socket of its own,
/// playing what a test scripts. Dropping it stops the thread and removes
/// the socket.
#[derive(Debug)]
pub struct ScriptedCompositor {
    socket: PathBuf,
    steps: Sender<Control>,
    wake: Arc<OwnedFd>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    _directory: tempfile::TempDir,
}

/// What the test thread sends the compositor's.
#[derive(Debug)]
enum Control {
    Play(Step),
    Stop,
}

impl ScriptedCompositor {
    /// Start a compositor offering `offer`, listening on a socket in a
    /// private directory of its own.
    ///
    /// # Errors
    /// The directory, the socket, the thread's wake descriptor or the thread
    /// could not be made.
    pub fn start(offer: Offer) -> std::io::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("flui-scripted-compositor")
            .tempdir()?;
        let socket = directory.path().join("wayland");
        let listening =
            ListeningSocket::bind_absolute(socket.clone()).map_err(std::io::Error::other)?;
        let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
        let shared = Arc::new(Shared::default());
        let (steps, received) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("flui-scripted-compositor".into())
            .spawn({
                let wake = Arc::clone(&wake);
                let shared = Arc::clone(&shared);
                move || serve(&offer, &listening, &wake, &received, &shared)
            })?;
        Ok(Self {
            socket,
            steps,
            wake,
            shared,
            thread: Some(thread),
            _directory: directory,
        })
    }

    /// The socket's path, which a host connects to.
    #[must_use]
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Play `step` at the compositor's next turn, after the steps played
    /// before it.
    pub fn play(&self, step: Step) {
        if self.steps.send(Control::Play(step)).is_ok() {
            self.ring();
        }
    }

    /// What the compositor has heard so far.
    #[must_use]
    pub fn client_activity(&self) -> ClientActivity {
        self.shared.client_activity.lock().clone()
    }

    fn ring(&self) {
        let _ = rustix::io::write(self.wake.as_fd(), &1_u64.to_ne_bytes());
    }
}

impl Drop for ScriptedCompositor {
    fn drop(&mut self) {
        let _ = self.steps.send(Control::Stop);
        self.ring();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The compositor's thread: accept clients, read their requests, play the
/// steps the test sends, until it says stop.
fn serve(
    offer: &Offer,
    listening: &ListeningSocket,
    wake: &OwnedFd,
    steps: &Receiver<Control>,
    shared: &Arc<Shared>,
) {
    let Ok(mut display) = Display::<Compositor>::new() else {
        return;
    };
    let mut state = Compositor::new(offer, &display.handle(), Arc::clone(shared));
    loop {
        let Ok(timeout) = rustix::time::Timespec::try_from(state.waits()) else {
            return;
        };
        let (accept, requests, woken) = {
            let mut fds = [
                PollFd::new(listening, PollFlags::IN),
                PollFd::new(&display, PollFlags::IN),
                PollFd::new(wake, PollFlags::IN),
            ];
            if poll(&mut fds, Some(&timeout)).is_err() {
                continue;
            }
            let ready = |fd: &PollFd<'_>| !fd.revents().is_empty();
            (ready(&fds[0]), ready(&fds[1]), ready(&fds[2]))
        };
        if woken {
            let _ = rustix::io::read(wake, &mut [0_u8; 8]);
        }
        if accept
            && let Ok(Some(stream)) = listening.accept()
            && let Ok(hang_up) = stream.try_clone()
        {
            let client = ClientState {
                shared: Arc::clone(shared),
            };
            if display
                .handle()
                .insert_client(stream, Arc::new(client))
                .is_ok()
            {
                state.connections.push(hang_up);
                shared.note(|client_activity| {
                    client_activity.clients = client_activity.clients.saturating_add(1);
                });
            }
        }
        if requests {
            let _ = display.dispatch_clients(&mut state);
        }
        loop {
            match steps.try_recv() {
                Ok(Control::Play(step)) => state.play(step, &display.handle()),
                Ok(Control::Stop) | Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => break,
            }
        }
        state.refresh();
        state.hang_up_if_asked();
        let _ = display.flush_clients();
    }
}

/// A connection's own data: it tells the shared record when it ends.
struct ClientState {
    shared: Arc<Shared>,
}

impl ClientData for ClientState {
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {
        self.shared.note(|client_activity| {
            client_activity.clients = client_activity.clients.saturating_sub(1);
            client_activity.disconnects = client_activity.disconnects.saturating_add(1);
        });
    }
}

/// A state a surface's next commit applies: set by a request since the last
/// commit, or left as it is. What it is set to may itself be nothing (a
/// detached buffer, an unset destination).
enum Pending<T> {
    Unchanged,
    Set(T),
}

impl<T> Pending<T> {
    /// What the commit applies, leaving nothing pending.
    fn take(&mut self) -> Option<T> {
        match std::mem::replace(self, Self::Unchanged) {
            Self::Set(value) => Some(value),
            Self::Unchanged => None,
        }
    }
}

/// The role a surface was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    None,
    Toplevel,
    Cursor,
    Popup,
}

/// What a surface holds: the state its next commit applies, and the state it
/// shows.
struct SurfaceState {
    surface: WlSurface,
    role: Role,
    pending_buffer: Pending<Option<WlBuffer>>,
    buffer: Option<WlBuffer>,
    pending_scale: Option<i32>,
    scale: i32,
    viewport: Option<WpViewport>,
    pending_destination: Pending<Option<(i32, i32)>>,
    destination: Option<(i32, i32)>,
    frames: Vec<WlCallback>,
    feedbacks: Vec<WpPresentationFeedback>,
}

impl SurfaceState {
    /// The buffer the surface shows, as a cursor shows it.
    fn cursor_image(&self) -> Option<CursorImage> {
        let size = self.buffer.as_ref()?.data::<ShmBuffer>()?.size;
        Some(CursorImage {
            size: (size.width, size.height),
            scale: self.scale,
            destination: self.destination,
        })
    }
}

/// The client's last toplevel.
struct ShellWindow {
    surface: WlSurface,
    /// The icon the next commit gives it.
    pending_icon: Pending<Vec<IconPicture>>,
    xdg: XdgSurface,
    xdg_toplevel: XdgToplevel,
    /// Whether its first configure was sent.
    first_sent: bool,
    /// The serials of the configures sent and not yet acknowledged.
    unacknowledged: Vec<u32>,
    /// The serial last acknowledged; `None` before the first, while the
    /// toplevel may commit no buffer.
    acknowledged: Option<u32>,
    /// The client acknowledged a configure that no commit applied yet.
    uncommitted: bool,
}

/// One announced output.
struct OutputSlot {
    offer: OutputOffer,
    global: Option<GlobalId>,
    bound: Vec<WlOutput>,
}

/// A buffer's size, the user data of its `wl_buffer`.
#[derive(Debug, Clone, Copy)]
struct BufferSize {
    width: i32,
    height: i32,
}

/// The user data of a `wl_buffer`: its size and where its pixels are.
struct ShmBuffer {
    size: BufferSize,
    offset: u64,
    memory: Arc<OwnedFd>,
}

impl ShmBuffer {
    /// The buffer's first four bytes, zero where the client shared fewer.
    fn first_pixel(&self) -> u32 {
        let mut pixel = [0_u8; 4];
        match rustix::io::pread(&self.memory, &mut pixel, self.offset) {
            Ok(4) => u32::from_le_bytes(pixel),
            _ => 0,
        }
    }
}

/// An icon a client is making, or made and has not destroyed.
struct ClientIcon {
    icon: XdgToplevelIconV1,
    buffers: Vec<WlBuffer>,
    pictures: Vec<IconPicture>,
    /// A toplevel was given it: it takes no other buffer.
    assigned: bool,
}

/// A pen the compositor told a client: the tool, the tablet it is on, and
/// the tablet seat both were announced on.
struct HeldPen {
    tool: ZwpTabletToolV2,
    tablet: ZwpTabletV2,
    seat: ZwpTabletSeatV2,
}
/// The compositor's state, on its own thread.
struct Compositor {
    offer: Offer,
    shared: Arc<Shared>,
    started: Instant,
    serial: u32,
    withhold: bool,
    hang_up_now: bool,
    /// The compositor's end of each connection, to close it by.
    connections: Vec<UnixStream>,
    surfaces: Vec<SurfaceState>,
    toplevel: Option<ShellWindow>,
    popups: Vec<Popup>,
    popups_made: u32,
    text_inputs: Vec<text_input::TextInput>,
    data_devices: Vec<drag::DataDevice>,
    /// Whether a drag is over a surface.
    dragged_over: bool,
    /// The surface the pointer is on.
    pointed: Option<WlSurface>,
    /// The seat, until it is removed.
    seat: Option<GlobalId>,
    outputs: Vec<OutputSlot>,
    pointers: Vec<WlPointer>,
    keyboards: Vec<WlKeyboard>,
    pinches: Vec<ZwpPointerGesturePinchV1>,
    touches: Vec<WlTouch>,
    swipes: Vec<ZwpPointerGestureSwipeV1>,
    holds: Vec<ZwpPointerGestureHoldV1>,
    /// Each pen told a client, with the tablet it is on and its tablet seat.
    pens: Vec<HeldPen>,
    withheld: Vec<WlCallback>,
    screen: Option<Screen>,
    icons: Vec<ClientIcon>,
    /// Each surface's fractional-scale object.
    fractional: Vec<(WlSurface, WpFractionalScaleV1)>,
}

impl Compositor {
    fn new(offer: &Offer, display: &DisplayHandle, shared: Arc<Shared>) -> Self {
        display.create_global::<Self, WlCompositor, ()>(offer.compositor, ());
        display.create_global::<Self, XdgWmBase, ()>(offer.shell, ());
        display.create_global::<Self, WlShm, ()>(1, ());
        if offer.viewporter {
            display.create_global::<Self, WpViewporter, ()>(1, ());
        }
        if offer.fractional_scale {
            display.create_global::<Self, WpFractionalScaleManagerV1, ()>(1, ());
        }
        if let Some(version) = offer.gestures {
            display.create_global::<Self, ZwpPointerGesturesV1, ()>(version, ());
        }
        let seat =
            (offer.seat).map(|version| display.create_global::<Self, WlSeat, ()>(version, ()));
        if offer.tablet {
            display.create_global::<Self, ZwpTabletManagerV2, ()>(1, ());
        }
        if offer.icon_sizes.is_some() {
            display.create_global::<Self, XdgToplevelIconManagerV1, ()>(1, ());
        }
        if offer.drags {
            display.create_global::<Self, WlDataDeviceManager, ()>(3, ());
        }
        if offer.text_input {
            display.create_global::<Self, ZwpTextInputManagerV3, ()>(1, ());
        }
        if offer.idle_inhibit {
            display.create_global::<Self, ZwpIdleInhibitManagerV1, ()>(1, ());
        }
        if offer.bell {
            display.create_global::<Self, XdgSystemBellV1, ()>(1, ());
        }
        if offer.activation {
            display.create_global::<Self, XdgActivationV1, ()>(1, ());
        }
        if offer.frames {
            display.create_global::<Self, ZxdgDecorationManagerV1, ()>(1, ());
        }
        if offer.exporter {
            display.create_global::<Self, ZxdgExporterV2, ()>(1, ());
        }
        if offer.refreshes.is_some() {
            display.create_global::<Self, WpPresentation, ()>(1, ());
        }
        let outputs = offer
            .outputs
            .iter()
            .enumerate()
            .map(|(place, output)| OutputSlot {
                offer: *output,
                global: Some(display.create_global::<Self, WlOutput, usize>(4, place)),
                bound: Vec::new(),
            })
            .collect();
        Self {
            withhold: offer.withhold_frame_callbacks,
            offer: offer.clone(),
            shared,
            started: Instant::now(),
            serial: 0,
            hang_up_now: false,
            connections: Vec::new(),
            surfaces: Vec::new(),
            toplevel: None,
            popups: Vec::new(),
            popups_made: 0,
            text_inputs: Vec::new(),
            data_devices: Vec::new(),
            dragged_over: false,
            pointed: None,
            seat,
            outputs,
            pointers: Vec::new(),
            keyboards: Vec::new(),
            pinches: Vec::new(),
            touches: Vec::new(),
            swipes: Vec::new(),
            holds: Vec::new(),
            pens: Vec::new(),
            withheld: Vec::new(),
            screen: offer.refreshes.map(Screen::new),
            icons: Vec::new(),
            fractional: Vec::new(),
        }
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    fn time(&self) -> u32 {
        u32::try_from(self.started.elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    /// How long to wait for something to read: until the screen's next refresh at most.
    fn waits(&self) -> Duration {
        self.screen.as_ref().map_or(TURN, |screen| {
            TURN.min((screen.next()).saturating_duration_since(Instant::now()))
        })
    }

    /// Carry out what the screen has to do by now.
    fn refresh(&mut self) {
        let time = self.time();
        if let Some(screen) = &mut self.screen {
            screen.turn(Instant::now(), time, |displayed_buffer| {
                self.shared.note(|client_activity| {
                    client_activity.displayed_buffers.push(displayed_buffer);
                });
            });
        }
    }

    fn icon_mut(&mut self, icon: &XdgToplevelIconV1) -> Option<&mut ClientIcon> {
        self.icons
            .iter_mut()
            .find(|held| held.icon.id() == icon.id())
    }

    fn surface_mut(&mut self, surface: &WlSurface) -> Option<&mut SurfaceState> {
        self.surfaces
            .iter_mut()
            .find(|held| held.surface.id() == surface.id())
    }

    /// Send the toplevel `configure`, its bounds first where the shell's
    /// version has them.
    fn configure(&mut self, configure: &Configure) {
        let serial = self.next_serial();
        let Some(toplevel) = &mut self.toplevel else {
            return;
        };
        if let Some((width, height)) = configure.bounds
            && toplevel.xdg_toplevel.version() >= 4
        {
            toplevel.xdg_toplevel.configure_bounds(width, height);
        }
        let states = configure
            .states
            .iter()
            .flat_map(|state| (state.protocol() as u32).to_ne_bytes())
            .collect();
        toplevel
            .xdg_toplevel
            .configure(configure.size.0, configure.size.1, states);
        toplevel.xdg.configure(serial);
        toplevel.first_sent = true;
        toplevel.unacknowledged.push(serial);
        self.shared
            .note(|client_activity| client_activity.configures.push(serial));
    }

    /// The pens of the toplevel's client: a pen of another client, or any
    /// pen while there is no toplevel, is told nothing of its surface.
    fn pens_of_toplevel(&self) -> impl Iterator<Item = &HeldPen> {
        let client = self
            .toplevel
            .as_ref()
            .and_then(|toplevel| toplevel.surface.client());
        self.pens
            .iter()
            .filter(move |pen| client.is_some() && pen.tool.client() == client)
    }

    fn play(&mut self, step: Step, display: &DisplayHandle) {
        match step {
            Step::Configure(configure) => self.configure(&configure),
            Step::PreferBufferScale(scale) => {
                if let Some(toplevel) = &self.toplevel
                    && toplevel.surface.version() >= 6
                {
                    toplevel.surface.preferred_buffer_scale(scale);
                }
            }
            Step::Enter(place) | Step::Leave(place) => {
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                let Some(slot) = self.outputs.get(place) else {
                    return;
                };
                for output in slot
                    .bound
                    .iter()
                    .filter(|output| output.client() == toplevel.surface.client())
                {
                    if matches!(step, Step::Enter(_)) {
                        toplevel.surface.enter(output);
                    } else {
                        toplevel.surface.leave(output);
                    }
                }
            }
            Step::RemoveOutput(place) => {
                if let Some(global) = self
                    .outputs
                    .get_mut(place)
                    .and_then(|slot| slot.global.take())
                {
                    display.remove_global::<Self>(global);
                }
            }
            Step::RemoveSeat => {
                if let Some(global) = self.seat.take() {
                    display.remove_global::<Self>(global);
                }
            }
            Step::PointerEnter { x, y } => {
                let serial = self.next_serial();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                self.pointed = Some(toplevel.surface.clone());
                for pointer in &self.pointers {
                    pointer.enter(serial, &toplevel.surface, x, y);
                    if pointer.version() >= 5 {
                        pointer.frame();
                    }
                }
            }
            Step::CloseToplevel => {
                if let Some(toplevel) = &self.toplevel {
                    toplevel.xdg_toplevel.close();
                }
            }
            Step::ConfigurePopup { popup, placed } => self.place_popup(popup, placed),
            Step::DismissPopup(popup) => self.dismiss_popup(popup),
            Step::PointerEnterPopup { popup, x, y } => {
                let left = self.next_serial();
                let serial = self.next_serial();
                let Some(surface) = self.popup_surface(popup).cloned() else {
                    return;
                };
                let before = self.pointed.replace(surface.clone());
                for pointer in &self.pointers {
                    if let Some(before) = before.as_ref().filter(|before| before.is_alive()) {
                        pointer.leave(left, before);
                    }
                    pointer.enter(serial, &surface, x, y);
                    if pointer.version() >= 5 {
                        pointer.frame();
                    }
                }
            }
            Step::PointerButton { down } => {
                /// `BTN_LEFT`.
                const PRIMARY: u32 = 0x110;
                let serial = self.next_serial();
                if down {
                    self.shared
                        .note(|client_activity| client_activity.presses.push(serial));
                }
                let time = self.time();
                let state = if down {
                    wl_pointer::ButtonState::Pressed
                } else {
                    wl_pointer::ButtonState::Released
                };
                for pointer in &self.pointers {
                    pointer.button(serial, time, PRIMARY, state);
                    if pointer.version() >= 5 {
                        pointer.frame();
                    }
                }
            }
            Step::KeyboardEnter => {
                let serial = self.next_serial();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for keyboard in &self.keyboards {
                    keyboard.enter(serial, &toplevel.surface, Vec::new());
                    keyboard.modifiers(serial, 0, 0, 0, 0);
                }
            }
            Step::Modifiers(depressed) => {
                let serial = self.next_serial();
                for keyboard in &self.keyboards {
                    keyboard.modifiers(serial, depressed, 0, 0, 0);
                }
            }
            Step::KeyboardEnterPopup { popup } => {
                let left = self.next_serial();
                let serial = self.next_serial();
                let popup = self.popup_surface(popup).cloned();
                let Some((popup, toplevel)) = popup.zip(self.toplevel.as_ref()) else {
                    return;
                };
                for keyboard in &self.keyboards {
                    keyboard.leave(left, &toplevel.surface);
                    keyboard.enter(serial, &popup, Vec::new());
                    keyboard.modifiers(serial, 0, 0, 0, 0);
                }
            }
            Step::TextInputEnterPopup { popup } => self.text_input_enters_popup(popup),
            Step::DragEnter { popup, x, y } => self.drag_enters(popup, (x, y)),
            Step::DragMotion { x, y } => self.drag_moves((x, y)),
            Step::DragLeave => self.drag_leaves(),
            Step::InputMethodWrites(text) => self.input_method_writes(text),
            Step::Key { code, down } => {
                let serial = self.next_serial();
                self.shared
                    .note(|client_activity| client_activity.presses.push(serial));
                let time = self.time();
                let state = if down {
                    wl_keyboard::KeyState::Pressed
                } else {
                    wl_keyboard::KeyState::Released
                };
                for keyboard in &self.keyboards {
                    keyboard.key(serial, time, code, state);
                }
            }
            Step::WithholdFrameCallbacks(withhold) => {
                self.withhold = withhold;
                if !withhold {
                    let time = self.time();
                    for callback in self.withheld.drain(..) {
                        callback.done(time);
                    }
                    self.shared
                        .note(|client_activity| client_activity.withheld = 0);
                }
            }
            Step::PreferFractionalScale(numerator) => {
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for (_, scale) in self
                    .fractional
                    .iter()
                    .filter(|(surface, _)| surface.id() == toplevel.surface.id())
                {
                    scale.preferred_scale(numerator);
                }
            }
            Step::HangUp => self.hang_up_now = true,
            Step::SwipeBegin { fingers } => {
                let serial = self.next_serial();
                let time = self.time();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for swipe in &self.swipes {
                    swipe.begin(serial, time, &toplevel.surface, fingers);
                }
            }
            Step::SwipeUpdate { dx, dy } => {
                let time = self.time();
                for swipe in &self.swipes {
                    swipe.update(time, dx, dy);
                }
            }
            Step::SwipeEnd { cancelled } => {
                let serial = self.next_serial();
                let time = self.time();
                for swipe in &self.swipes {
                    swipe.end(serial, time, i32::from(cancelled));
                }
            }
            Step::HoldBegin { fingers } => {
                let serial = self.next_serial();
                let time = self.time();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for hold in &self.holds {
                    hold.begin(serial, time, &toplevel.surface, fingers);
                }
            }
            Step::HoldEnd { cancelled } => {
                let serial = self.next_serial();
                let time = self.time();
                for hold in &self.holds {
                    hold.end(serial, time, i32::from(cancelled));
                }
            }
            Step::PinchBegin { fingers } => {
                let serial = self.next_serial();
                let time = self.time();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for pinch in &self.pinches {
                    pinch.begin(serial, time, &toplevel.surface, fingers);
                }
            }
            Step::PinchUpdate {
                dx,
                dy,
                scale,
                rotation,
            } => {
                let time = self.time();
                for pinch in &self.pinches {
                    pinch.update(time, dx, dy, scale, rotation);
                }
            }
            Step::PinchEnd { cancelled } => {
                let serial = self.next_serial();
                let time = self.time();
                for pinch in &self.pinches {
                    pinch.end(serial, time, i32::from(cancelled));
                }
            }
            Step::TouchDown { id, x, y } => {
                let serial = self.next_serial();
                let time = self.time();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for touch in &self.touches {
                    touch.down(serial, time, &toplevel.surface, id, x, y);
                    touch.frame();
                }
            }
            Step::TouchMotion { id, x, y } => {
                let time = self.time();
                for touch in &self.touches {
                    touch.motion(time, id, x, y);
                    touch.frame();
                }
            }
            Step::TouchUp { id } => {
                let serial = self.next_serial();
                let time = self.time();
                for touch in &self.touches {
                    touch.up(serial, time, id);
                    touch.frame();
                }
            }
            Step::TouchCancel => {
                for touch in &self.touches {
                    touch.cancel();
                }
            }
            Step::PenIn { x, y } => {
                let serial = self.next_serial();
                let time = self.time();
                let Some(toplevel) = &self.toplevel else {
                    return;
                };
                for pen in self.pens_of_toplevel() {
                    pen.tool
                        .proximity_in(serial, &pen.tablet, &toplevel.surface);
                    pen.tool.motion(x, y);
                    pen.tool.frame(time);
                }
            }
            Step::PenMotion {
                x,
                y,
                pressure,
                tilt: (tilt_x, tilt_y),
            } => {
                let time = self.time();
                for pen in self.pens_of_toplevel() {
                    pen.tool.motion(x, y);
                    pen.tool.pressure(pressure_units(pressure));
                    pen.tool.tilt(tilt_x, tilt_y);
                    pen.tool.frame(time);
                }
            }
            Step::PenDown { pressure } => {
                let serial = self.next_serial();
                let time = self.time();
                for pen in self.pens_of_toplevel() {
                    pen.tool.down(serial);
                    pen.tool.pressure(pressure_units(pressure));
                    pen.tool.frame(time);
                }
            }
            Step::PenUp => {
                let time = self.time();
                for pen in self.pens_of_toplevel() {
                    pen.tool.up();
                    pen.tool.pressure(0);
                    pen.tool.frame(time);
                }
            }
            Step::PenOut => {
                let time = self.time();
                for pen in self.pens_of_toplevel() {
                    pen.tool.proximity_out();
                    pen.tool.frame(time);
                }
            }
            Step::TabletReplugged => {
                for pen in &mut self.pens {
                    pen.tablet.removed();
                    let Some(client) = pen.seat.client() else {
                        continue;
                    };
                    let Ok(tablet) = client.create_resource::<ZwpTabletV2, (), Self>(
                        display,
                        pen.seat.version(),
                        (),
                    ) else {
                        continue;
                    };
                    pen.seat.tablet_added(&tablet);
                    tablet.name("FLUI scripted tablet".to_owned());
                    tablet.done();
                    pen.tablet = tablet;
                }
            }
        }
    }

    /// Close every connection, if a step or the offer asked for it: each
    /// client reads the end of its socket at once, whatever it waits for.
    fn hang_up_if_asked(&mut self) {
        if !std::mem::take(&mut self.hang_up_now) {
            return;
        }
        for connection in self.connections.drain(..) {
            let _ = connection.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Post `code` on `resource`, and keep a record of it.
    fn post<I: Resource>(&self, display: &DisplayHandle, resource: &I, code: u32, message: String) {
        self.shared.note(|client_activity| {
            client_activity.errors.push(PostedError {
                interface: I::interface().name,
                code,
                message: message.clone(),
            });
        });
        display.post_error(resource, code, message);
    }

    /// Whether `toplevel` is the last one the client made.
    fn is_last_toplevel(&self, toplevel: &XdgToplevel) -> bool {
        self.toplevel
            .as_ref()
            .is_some_and(|held| held.xdg_toplevel.id() == toplevel.id())
    }

    /// Apply what `surface` holds pending, as its commit does.
    fn commit(&mut self, surface: &WlSurface, display: &DisplayHandle) {
        let withhold = self.withhold;
        let time = self.time();
        let Some(held) = self.surface_mut(surface) else {
            return;
        };
        let mut replaced = None;
        let mut new_buffer = false;
        if let Some(buffer) = held.pending_buffer.take() {
            new_buffer = buffer.is_some();
            replaced = std::mem::replace(&mut held.buffer, buffer);
        }
        if let Some(scale) = held.pending_scale.take() {
            held.scale = scale;
        }
        if let Some(destination) = held.pending_destination.take() {
            held.destination = destination;
        }
        let role = held.role;
        let scale = held.scale;
        let destination = held.destination;
        let size = held
            .buffer
            .as_ref()
            .and_then(|buffer| Some(buffer.data::<ShmBuffer>()?.size));
        let frames = std::mem::take(&mut held.frames);
        let feedbacks = std::mem::take(&mut held.feedbacks);
        if let Some(old) = replaced
            && held.buffer.as_ref().is_none_or(|now| now.id() != old.id())
            && old.is_alive()
        {
            old.release();
        }
        // A strict compositor's rule: with no viewport destination, a
        // buffer's sides are multiples of its scale.
        if let Some(size) = size
            && destination.is_none()
            && scale > 0
            && (size.width % scale != 0 || size.height % scale != 0)
        {
            self.post(
                display,
                surface,
                wl_surface::Error::InvalidSize as u32,
                format!(
                    "a buffer of {}x{} is not a multiple of its scale {scale}",
                    size.width, size.height
                ),
            );
            return;
        }
        // A toplevel draws nothing before it acknowledged its first configure.
        if role == Role::Toplevel
            && new_buffer
            && let Some(toplevel) = &self.toplevel
            && toplevel.surface.id() == surface.id()
            && toplevel.acknowledged.is_none()
        {
            let xdg = toplevel.xdg.clone();
            self.post(
                display,
                &xdg,
                xdg_surface::Error::UnconfiguredBuffer as u32,
                "a buffer committed before the first configure was acknowledged".to_owned(),
            );
            return;
        }
        let asked = u32::try_from(frames.len()).unwrap_or(u32::MAX);
        let mut answered = frames;
        if withhold {
            self.withheld.append(&mut answered);
        }
        if role != Role::Toplevel || self.screen.is_none() {
            for callback in answered.drain(..) {
                callback.done(time);
            }
        }
        match role {
            Role::Toplevel => {
                let first_configure = self
                    .toplevel
                    .as_ref()
                    .is_some_and(|toplevel| !toplevel.first_sent && !new_buffer);
                let configure_without_frame = self
                    .toplevel
                    .as_mut()
                    .filter(|toplevel| toplevel.surface.id() == surface.id())
                    .is_some_and(|toplevel| std::mem::take(&mut toplevel.uncommitted))
                    && !new_buffer;
                let icon = self
                    .toplevel
                    .as_mut()
                    .filter(|toplevel| toplevel.surface.id() == surface.id())
                    .and_then(|toplevel| toplevel.pending_icon.take());
                self.shared.note(|client_activity| {
                    client_activity.frame_callbacks =
                        client_activity.frame_callbacks.saturating_add(asked);
                    if withhold {
                        client_activity.withheld = client_activity.withheld.saturating_add(asked);
                    }
                    if let Some(icon) = icon {
                        client_activity.icon = icon;
                    }
                    if configure_without_frame {
                        client_activity.configures_without_frame =
                            client_activity.configures_without_frame.saturating_add(1);
                    }
                    if new_buffer {
                        client_activity.frames = client_activity.frames.saturating_add(1);
                        client_activity.buffer = size.map(|size| (size.width, size.height));
                    }
                });
                if let Some(screen) = &mut self.screen {
                    screen.commit(Commit {
                        frame: self.shared.client_activity.lock().frames,
                        callbacks: answered,
                        feedbacks,
                    });
                }
                if new_buffer && self.offer.hang_up == Some(HangUp::OnFirstFrame) {
                    self.offer.hang_up = None;
                    self.hang_up_now = true;
                }
                if first_configure && let Some(first) = self.offer.first.clone() {
                    self.configure(&first);
                }
            }
            Role::Cursor => {
                if let Some(size) = size
                    && new_buffer
                {
                    self.shared.note(|client_activity| {
                        client_activity.cursor.push(CursorImage {
                            size: (size.width, size.height),
                            scale,
                            destination,
                        });
                    });
                }
            }
            Role::Popup => {
                let size = size.filter(|_| new_buffer);
                let size = size.map(|size| (size.width, size.height));
                self.popup_committed(surface, size, destination, display);
            }
            Role::None => {}
        }
    }
}

impl GlobalDispatch<WlCompositor, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlCompositor>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlCompositor, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlCompositor,
        request: wl_compositor::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                let surface = data_init.init(id, ());
                state.surfaces.push(SurfaceState {
                    surface,
                    role: Role::None,
                    pending_buffer: Pending::Unchanged,
                    buffer: None,
                    pending_scale: None,
                    scale: 1,
                    viewport: None,
                    pending_destination: Pending::Unchanged,
                    destination: None,
                    frames: Vec::new(),
                    feedbacks: Vec::new(),
                });
            }
            wl_compositor::Request::CreateRegion { id } => {
                data_init.init(id, Region::default());
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSurface, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        surface: &WlSurface,
        request: wl_surface::Request,
        (): &(),
        display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_surface::Request::Attach { buffer, .. } => {
                if let Some(held) = state.surface_mut(surface) {
                    held.pending_buffer = Pending::Set(buffer);
                }
            }
            wl_surface::Request::Frame { callback } => {
                let callback = data_init.init(callback, ());
                if let Some(held) = state.surface_mut(surface) {
                    held.frames.push(callback);
                }
            }
            wl_surface::Request::SetBufferScale { scale } if scale < 1 => {
                state.post(
                    display,
                    surface,
                    wl_surface::Error::InvalidScale as u32,
                    format!("a buffer scale of {scale}"),
                );
            }
            wl_surface::Request::SetBufferScale { scale } => {
                if let Some(held) = state.surface_mut(surface) {
                    held.pending_scale = Some(scale);
                }
            }
            wl_surface::Request::SetInputRegion { region } => {
                state.popup_input(surface, region.as_ref());
            }
            wl_surface::Request::Commit => state.commit(surface, display),
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, surface: &WlSurface, (): &()) {
        state
            .surfaces
            .retain(|held| held.surface.id() != surface.id());
    }
}

impl Dispatch<WlCallback, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlCallback,
        _: wayland_server::protocol::wl_callback::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, callback: &WlCallback, (): &()) {
        state.withheld.retain(|held| held.id() != callback.id());
    }
}

impl GlobalDispatch<WlShm, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlShm>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let shm = data_init.init(resource, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl Dispatch<WlShm, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlShm,
        request: wl_shm::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm::Request::CreatePool { id, fd, .. } = request {
            data_init.init(id, Arc::new(fd));
        }
    }
}

impl Dispatch<WlShmPool, Arc<OwnedFd>> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlShmPool,
        request: wl_shm_pool::Request,
        memory: &Arc<OwnedFd>,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm_pool::Request::CreateBuffer {
            id,
            offset,
            width,
            height,
            ..
        } = request
        {
            data_init.init(
                id,
                ShmBuffer {
                    size: BufferSize { width, height },
                    offset: u64::try_from(offset).unwrap_or_default(),
                    memory: Arc::clone(memory),
                },
            );
        }
    }
}

impl Dispatch<WlBuffer, ShmBuffer> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        buffer: &WlBuffer,
        request: wl_buffer::Request,
        _: &ShmBuffer,
        display: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if matches!(request, wl_buffer::Request::Destroy)
            && let Some(held) = state
                .icons
                .iter()
                .find(|held| held.buffers.iter().any(|kept| kept.id() == buffer.id()))
        {
            state.post(
                display,
                &held.icon,
                xdg_toplevel_icon_v1::Error::NoBuffer as u32,
                "an icon's buffer was destroyed before the icon".to_owned(),
            );
        }
    }
}

impl GlobalDispatch<XdgToplevelIconManagerV1, ()> for Compositor {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgToplevelIconManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        for size in state.offer.icon_sizes.iter().flatten() {
            manager.icon_size(*size);
        }
        manager.done();
    }
}

impl Dispatch<XdgToplevelIconManagerV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgToplevelIconManagerV1,
        request: xdg_toplevel_icon_manager_v1::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_toplevel_icon_manager_v1::Request::CreateIcon { id } => {
                let icon = data_init.init(id, ());
                state.icons.push(ClientIcon {
                    icon,
                    buffers: Vec::new(),
                    pictures: Vec::new(),
                    assigned: false,
                });
            }
            xdg_toplevel_icon_manager_v1::Request::SetIcon { toplevel, icon } => {
                let mut pictures = Vec::new();
                if let Some(held) = icon.and_then(|icon| state.icon_mut(&icon)) {
                    held.assigned = true;
                    pictures.clone_from(&held.pictures);
                }
                if let Some(window) = &mut state.toplevel
                    && window.xdg_toplevel.id() == toplevel.id()
                {
                    window.pending_icon = Pending::Set(pictures);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgToplevelIconV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        icon: &XdgToplevelIconV1,
        request: xdg_toplevel_icon_v1::Request,
        (): &(),
        display: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let xdg_toplevel_icon_v1::Request::AddBuffer { buffer, scale } = request else {
            return;
        };
        let square = buffer
            .data::<ShmBuffer>()
            .filter(|data| data.size.width == data.size.height);
        let refusal = match (state.icon_mut(icon), square) {
            (Some(held), _) if held.assigned => (
                xdg_toplevel_icon_v1::Error::Immutable,
                "a buffer added to an icon a toplevel was given",
            ),
            (Some(held), Some(data)) => {
                held.pictures.push(IconPicture {
                    side: data.size.width,
                    scale,
                    first_pixel: data.first_pixel(),
                });
                held.buffers.push(buffer);
                return;
            }
            (Some(_), None) => (
                xdg_toplevel_icon_v1::Error::InvalidBuffer,
                "an icon's buffer is a square in shared memory",
            ),
            (None, _) => return,
        };
        let (error, message) = refusal;
        state.post(display, icon, error as u32, message.to_owned());
    }

    fn destroyed(state: &mut Self, _: ClientId, icon: &XdgToplevelIconV1, (): &()) {
        state.icons.retain(|held| held.icon.id() != icon.id());
    }
}

impl GlobalDispatch<ZwpIdleInhibitManagerV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpIdleInhibitManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpIdleInhibitManagerV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpIdleInhibitManagerV1,
        request: zwp_idle_inhibit_manager_v1::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_idle_inhibit_manager_v1::Request::CreateInhibitor { id, surface } = request {
            let of_the_toplevel = state
                .toplevel
                .as_ref()
                .is_some_and(|toplevel| toplevel.surface.id() == surface.id());
            data_init.init(id, of_the_toplevel);
            if of_the_toplevel {
                state
                    .shared
                    .note(|client_activity| client_activity.inhibitors += 1);
            }
        }
    }
}

/// The inhibitor's data says whether it is on the toplevel's surface.
impl Dispatch<ZwpIdleInhibitorV1, bool> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpIdleInhibitorV1,
        _: zwp_idle_inhibitor_v1::Request,
        _: &bool,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // Its one request destroys it.
    }

    fn destroyed(state: &mut Self, _: ClientId, _: &ZwpIdleInhibitorV1, of_the_toplevel: &bool) {
        if *of_the_toplevel {
            state
                .shared
                .note(|client_activity| client_activity.inhibitors -= 1);
        }
    }
}

impl GlobalDispatch<XdgSystemBellV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgSystemBellV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgSystemBellV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgSystemBellV1,
        request: xdg_system_bell_v1::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if matches!(request, xdg_system_bell_v1::Request::Ring { .. }) {
            state
                .shared
                .note(|client_activity| client_activity.bells += 1);
        }
    }
}

impl GlobalDispatch<XdgActivationV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgActivationV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

/// The token of a request that named the input it comes from, and of one that
/// named none.
const TOKENS: [(bool, &str); 2] = [(true, "from an input"), (false, "from nothing")];

impl Dispatch<XdgActivationV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgActivationV1,
        request: xdg_activation_v1::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_activation_v1::Request::GetActivationToken { id } => {
                data_init.init(id, AtomicBool::new(false));
            }
            xdg_activation_v1::Request::Activate { token, .. } => {
                if let Some((named, _)) = TOKENS.iter().find(|(_, granted)| *granted == token) {
                    state
                        .shared
                        .note(|client_activity| client_activity.activations.push(*named));
                } else {
                    state
                        .shared
                        .note(|client_activity| client_activity.given_tokens.push(token));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgActivationTokenV1, AtomicBool> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        token: &XdgActivationTokenV1,
        request: xdg_activation_token_v1::Request,
        names_input: &AtomicBool,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_activation_token_v1::Request::SetSerial { .. } => {
                names_input.store(true, Ordering::Relaxed);
            }
            xdg_activation_token_v1::Request::Commit => {
                let named = names_input.load(Ordering::Relaxed);
                for (_, granted) in TOKENS.iter().filter(|(names, _)| *names == named) {
                    token.done((*granted).to_owned());
                }
            }
            _ => {}
        }
    }
}

impl GlobalDispatch<ZxdgDecorationManagerV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgDecorationManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgDecorationManagerV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZxdgDecorationManagerV1,
        request: zxdg_decoration_manager_v1::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_decoration_manager_v1::Request::GetToplevelDecoration { id, toplevel } = request
        {
            data_init.init(id, toplevel);
        }
    }
}

impl Dispatch<ZxdgToplevelDecorationV1, XdgToplevel> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        decoration: &ZxdgToplevelDecorationV1,
        request: zxdg_toplevel_decoration_v1::Request,
        toplevel: &XdgToplevel,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let zxdg_toplevel_decoration_v1::Request::SetMode { mode } = request else {
            return;
        };
        let Ok(mode) = mode.into_result() else {
            return;
        };
        decoration.configure(mode);
        if !state.is_last_toplevel(toplevel) {
            return;
        }
        state.shared.note(|client_activity| {
            if let Some(asked) = &mut client_activity.toplevel {
                asked.framed = Some(mode == zxdg_toplevel_decoration_v1::Mode::ServerSide);
            }
        });
    }
}

impl GlobalDispatch<ZxdgExporterV2, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgExporterV2>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZxdgExporterV2, ()> for Compositor {
    /// An export is named at once, as the protocol has it.
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgExporterV2,
        request: zxdg_exporter_v2::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_exporter_v2::Request::ExportToplevel { id, .. } = request {
            let mut handle = String::new();
            state.shared.note(|client_activity| {
                client_activity.exports += 1;
                handle = format!("flui-export-{}", client_activity.exports);
                client_activity.exported.push(handle.clone());
            });
            let exported = data_init.init(id, handle.clone());
            exported.handle(handle);
        }
    }
}

impl Dispatch<ZxdgExportedV2, String> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZxdgExportedV2,
        _: zxdg_exported_v2::Request,
        _: &String,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // `destroy` is its one request, answered by `destroyed`.
    }

    fn destroyed(state: &mut Self, _: ClientId, _: &ZxdgExportedV2, handle: &String) {
        state
            .shared
            .note(|client_activity| client_activity.exported.retain(|live| live != handle));
    }
}

impl GlobalDispatch<WpViewporter, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpViewporter>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpViewporter, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpViewporter,
        request: wp_viewporter::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_viewporter::Request::GetViewport { id, surface } = request {
            let viewport = data_init.init(id, surface.clone());
            if let Some(held) = state.surface_mut(&surface) {
                held.viewport = Some(viewport);
            }
        }
    }
}

impl Dispatch<WpViewport, WlSurface> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpViewport,
        request: wp_viewport::Request,
        surface: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let wp_viewport::Request::SetDestination { width, height } = request
            && let Some(held) = state.surface_mut(surface)
        {
            // `-1` by `-1` unsets the destination.
            held.pending_destination =
                Pending::Set((width > 0 && height > 0).then_some((width, height)));
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, _: &WpViewport, surface: &WlSurface) {
        if let Some(held) = state.surface_mut(surface) {
            held.viewport = None;
            held.pending_destination = Pending::Set(None);
        }
    }
}

impl GlobalDispatch<WpFractionalScaleManagerV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpFractionalScaleManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WpFractionalScaleManagerV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpFractionalScaleManagerV1,
        request: wp_fractional_scale_manager_v1::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_fractional_scale_manager_v1::Request::GetFractionalScale { id, surface } = request
        {
            let scale = data_init.init(id, ());
            state.fractional.push((surface, scale));
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpFractionalScaleV1,
        _: wp_fractional_scale_v1::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, scale: &WpFractionalScaleV1, (): &()) {
        state.fractional.retain(|(_, held)| held.id() != scale.id());
    }
}

impl GlobalDispatch<XdgWmBase, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgWmBase>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<XdgWmBase, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        wm_base: &XdgWmBase,
        request: xdg_wm_base::Request,
        (): &(),
        display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                let has_buffer = state.surface_mut(&surface).is_some_and(|held| {
                    held.buffer.is_some() || matches!(held.pending_buffer, Pending::Set(Some(_)))
                });
                data_init.init(id, surface);
                if has_buffer {
                    state.post(
                        display,
                        wm_base,
                        xdg_wm_base::Error::InvalidSurfaceState as u32,
                        "a surface with a buffer was made an xdg_surface".to_owned(),
                    );
                }
            }
            xdg_wm_base::Request::CreatePositioner { id } => {
                data_init.init(id, Place::default());
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, WlSurface> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        xdg: &XdgSurface,
        request: xdg_surface::Request,
        surface: &WlSurface,
        display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_surface::Request::GetToplevel { id } => {
                let toplevel = data_init.init(id, surface.clone());
                state.shared.note(|client_activity| {
                    client_activity.toplevels = client_activity.toplevels.saturating_add(1);
                    client_activity.toplevel = Some(AskedToplevel::default());
                    client_activity.icon.clear();
                });
                if let Some(held) = state.surface_mut(surface) {
                    held.role = Role::Toplevel;
                }
                state.toplevel = Some(ShellWindow {
                    surface: surface.clone(),
                    pending_icon: Pending::Unchanged,
                    xdg: xdg.clone(),
                    xdg_toplevel: toplevel,
                    first_sent: false,
                    unacknowledged: Vec::new(),
                    acknowledged: None,
                    uncommitted: false,
                });
                if state.offer.hang_up == Some(HangUp::OnToplevel) {
                    state.offer.hang_up = None;
                    state.hang_up_now = true;
                }
            }
            xdg_surface::Request::GetPopup {
                id,
                parent,
                positioner,
            } => state.open_popup(
                (xdg, surface),
                id,
                (parent, &positioner),
                display,
                data_init,
            ),
            request if state.popup_request(surface, &request, display) => {}
            xdg_surface::Request::AckConfigure { serial } => {
                state
                    .shared
                    .note(|client_activity| client_activity.acknowledged.push(serial));
                let Some(toplevel) = state
                    .toplevel
                    .as_mut()
                    .filter(|toplevel| toplevel.xdg.id() == xdg.id())
                else {
                    return;
                };
                // A serial is acknowledged once, and acknowledging one
                // acknowledges the older ones with it.
                if toplevel.unacknowledged.contains(&serial) {
                    toplevel.unacknowledged.retain(|sent| *sent > serial);
                    toplevel.acknowledged = Some(serial);
                    toplevel.uncommitted = true;
                } else {
                    let acknowledged = toplevel.acknowledged;
                    state.post(
                        display,
                        xdg,
                        xdg_surface::Error::InvalidSerial as u32,
                        format!(
                            "serial {serial} was never sent, or is older than the {acknowledged:?} acknowledged"
                        ),
                    );
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgToplevel, WlSurface> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        toplevel: &XdgToplevel,
        request: xdg_toplevel::Request,
        _: &WlSurface,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // The strict reading of a compositor: a toplevel that is not mapped is
        // nobody's parent.
        if let xdg_toplevel::Request::SetParent {
            parent: Some(parent),
        } = &request
            && parent.is_alive()
            && parent.id() != toplevel.id()
            && let Some(surface) = parent.data::<WlSurface>()
            && state
                .surface_mut(surface)
                .is_some_and(|held| held.buffer.is_some())
        {
            state
                .shared
                .note(|client_activity| client_activity.owned += 1);
        }
        if !state.is_last_toplevel(toplevel) {
            return;
        }
        state.shared.note(|client_activity| {
            let Some(asked) = &mut client_activity.toplevel else {
                return;
            };
            match request {
                xdg_toplevel::Request::SetTitle { title } => asked.title = Some(title),
                xdg_toplevel::Request::SetAppId { app_id } => asked.app_id = Some(app_id),
                xdg_toplevel::Request::SetMinSize { width, height } => {
                    asked.min_size = (width, height);
                }
                xdg_toplevel::Request::SetMaximized => asked.maximized = true,
                xdg_toplevel::Request::UnsetMaximized => asked.maximized = false,
                xdg_toplevel::Request::SetMaxSize { width, height } => {
                    asked.max_size = (width, height);
                }
                xdg_toplevel::Request::SetFullscreen { output } => {
                    asked.fullscreen = true;
                    asked.fullscreen_on = output.and_then(|output| output.data::<usize>().copied());
                }
                xdg_toplevel::Request::UnsetFullscreen => asked.fullscreen = false,
                _ => {}
            }
        });
    }

    fn destroyed(state: &mut Self, _: ClientId, toplevel: &XdgToplevel, _: &WlSurface) {
        if state.is_last_toplevel(toplevel) {
            state.toplevel = None;
            state.shared.note(|client_activity| {
                client_activity.toplevel = None;
                client_activity.ended.push(Ended::Toplevel);
            });
        }
    }
}

impl GlobalDispatch<WlOutput, usize> for Compositor {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlOutput>,
        place: &usize,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let output = data_init.init(resource, *place);
        let Some(slot) = state.outputs.get_mut(*place) else {
            return;
        };
        let OutputOffer {
            size: (width, height),
            scale,
        } = slot.offer;
        output.geometry(
            0,
            0,
            width / 4,
            height / 4,
            wl_output::Subpixel::Unknown,
            "FLUI".into(),
            format!("scripted output {place}"),
            wl_output::Transform::Normal,
        );
        output.mode(
            wl_output::Mode::Current | wl_output::Mode::Preferred,
            width,
            height,
            60_000,
        );
        if output.version() >= 2 {
            output.scale(scale);
        }
        if output.version() >= 4 {
            output.name(format!("SCRIPTED-{place}"));
        }
        if output.version() >= 2 {
            output.done();
        }
        slot.bound.push(output);
    }
}

impl Dispatch<WlOutput, usize> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlOutput,
        _: wl_output::Request,
        _: &usize,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, output: &WlOutput, place: &usize) {
        if let Some(slot) = state.outputs.get_mut(*place) {
            slot.bound.retain(|held| held.id() != output.id());
        }
    }
}

impl GlobalDispatch<WlSeat, ()> for Compositor {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlSeat>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let seat = data_init.init(resource, ());
        let mut capabilities = wl_seat::Capability::Pointer | wl_seat::Capability::Keyboard;
        if state.offer.touch {
            capabilities |= wl_seat::Capability::Touch;
        }
        seat.capabilities(capabilities);
        if seat.version() >= 2 {
            seat.name("seat0".into());
        }
    }
}

impl Dispatch<WlSeat, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlSeat,
        request: wl_seat::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_seat::Request::GetPointer { id } => {
                let pointer = data_init.init(id, ());
                state.pointers.push(pointer);
            }
            wl_seat::Request::GetKeyboard { id } => {
                let keyboard = data_init.init(id, ());
                if let Some((file, size)) = keymap_file() {
                    keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1, file.as_fd(), size);
                }
                // A seat older than version 4 has no word for the repeat.
                if keyboard.version() >= 4 {
                    keyboard.repeat_info(25, 600);
                }
                state.keyboards.push(keyboard);
            }
            wl_seat::Request::GetTouch { id } => {
                state.touches.push(data_init.init(id, ()));
                state.shared.note(|client_activity| {
                    client_activity.touches = client_activity.touches.saturating_add(1);
                });
            }
            _ => {}
        }
    }
}

/// [`KEYMAP`] in a file, as a keyboard shares it, with its size.
fn keymap_file() -> Option<(std::fs::File, u32)> {
    use std::io::Write as _;

    let mut file = tempfile::tempfile().ok()?;
    file.write_all(KEYMAP).ok()?;
    Some((file, u32::try_from(KEYMAP.len()).ok()?))
}

impl Dispatch<WlPointer, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        pointer: &WlPointer,
        request: wl_pointer::Request,
        (): &(),
        display: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // The cursor shows what the surface holds now: a client draws it
        // before it names it, and draws it again on the surface later.
        if let wl_pointer::Request::SetCursor {
            surface: Some(surface),
            ..
        } = request
            && let Some(held) = state.surface_mut(&surface)
        {
            if held.role == Role::Toplevel {
                state.post(
                    display,
                    pointer,
                    wl_pointer::Error::Role as u32,
                    "a cursor set on a toplevel's surface".to_owned(),
                );
                return;
            }
            held.role = Role::Cursor;
            if let Some(image) = held.cursor_image() {
                state
                    .shared
                    .note(|client_activity| client_activity.cursor.push(image));
            }
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, pointer: &WlPointer, (): &()) {
        state.pointers.retain(|held| held.id() != pointer.id());
    }
}

impl Dispatch<WlKeyboard, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlKeyboard,
        _: wl_keyboard::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, keyboard: &WlKeyboard, (): &()) {
        state.keyboards.retain(|held| held.id() != keyboard.id());
    }
}

impl GlobalDispatch<ZwpPointerGesturesV1, ()> for Compositor {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpPointerGesturesV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        let version = manager.version();
        state
            .shared
            .note(|client_activity| client_activity.gestures = Some(version));
    }
}

impl Dispatch<ZwpPointerGesturesV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpPointerGesturesV1,
        request: zwp_pointer_gestures_v1::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_pointer_gestures_v1::Request::GetSwipeGesture { id, .. } => {
                state.swipes.push(data_init.init(id, ()));
                state.shared.note(|client_activity| {
                    client_activity.swipes = client_activity.swipes.saturating_add(1);
                });
            }
            zwp_pointer_gestures_v1::Request::GetPinchGesture { id, .. } => {
                state.pinches.push(data_init.init(id, ()));
                state.shared.note(|client_activity| {
                    client_activity.pinches = client_activity.pinches.saturating_add(1);
                });
            }
            zwp_pointer_gestures_v1::Request::GetHoldGesture { id, .. } => {
                state.holds.push(data_init.init(id, ()));
                state.shared.note(|client_activity| {
                    client_activity.holds = client_activity.holds.saturating_add(1);
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpPointerGestureSwipeV1,
        _: zwp_pointer_gesture_swipe_v1::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, swipe: &ZwpPointerGestureSwipeV1, (): &()) {
        state.swipes.retain(|held| held.id() != swipe.id());
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpPointerGesturePinchV1,
        _: zwp_pointer_gesture_pinch_v1::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, pinch: &ZwpPointerGesturePinchV1, (): &()) {
        state.pinches.retain(|held| held.id() != pinch.id());
    }
}

impl Dispatch<WlTouch, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlTouch,
        _: wl_touch::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, touch: &WlTouch, (): &()) {
        state.touches.retain(|held| held.id() != touch.id());
    }
}

impl Dispatch<ZwpPointerGestureHoldV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpPointerGestureHoldV1,
        _: zwp_pointer_gesture_hold_v1::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, hold: &ZwpPointerGestureHoldV1, (): &()) {
        state.holds.retain(|held| held.id() != hold.id());
    }
}

/// `pressure`, 0 to 1, in the protocol's units (0 to 65535), clamped.
fn pressure_units(pressure: f64) -> u32 {
    // The clamp holds the product in 0..=65535, which a u32 holds exactly.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=65535 first"
    )]
    let units = (pressure.clamp(0.0, 1.0) * 65535.0).round() as u32;
    units
}

impl GlobalDispatch<ZwpTabletManagerV2, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwpTabletManagerV2>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpTabletManagerV2, ()> for Compositor {
    fn request(
        state: &mut Self,
        client: &Client,
        _: &ZwpTabletManagerV2,
        request: zwp_tablet_manager_v2::Request,
        (): &(),
        display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let zwp_tablet_manager_v2::Request::GetTabletSeat { tablet_seat, .. } = request else {
            return;
        };
        let tablet_seat = data_init.init(tablet_seat, ());
        state.shared.note(|client_activity| {
            client_activity.tablet_seats = client_activity.tablet_seats.saturating_add(1);
        });
        let version = tablet_seat.version();
        // One tablet and one pen on it, each announced before its `done`.
        let Ok(tablet) = client.create_resource::<ZwpTabletV2, (), Self>(display, version, ())
        else {
            return;
        };
        tablet_seat.tablet_added(&tablet);
        tablet.name("FLUI scripted tablet".to_owned());
        tablet.done();
        let Ok(pen) = client.create_resource::<ZwpTabletToolV2, (), Self>(display, version, ())
        else {
            return;
        };
        tablet_seat.tool_added(&pen);
        pen._type(zwp_tablet_tool_v2::Type::Pen);
        pen.capability(zwp_tablet_tool_v2::Capability::Pressure);
        pen.capability(zwp_tablet_tool_v2::Capability::Tilt);
        pen.done();
        state.pens.push(HeldPen {
            tool: pen,
            tablet,
            seat: tablet_seat,
        });
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletSeatV2,
        _: zwp_tablet_seat_v2::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletV2, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletV2,
        _: zwp_tablet_v2::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, tablet: &ZwpTabletV2, (): &()) {
        state.shared.note(|client_activity| {
            client_activity.tablets_released = client_activity.tablets_released.saturating_add(1);
        });
        // A pen on a tablet the client let go of can come into proximity no
        // more: `proximity_in` names its tablet.
        state
            .pens
            .retain(|held| Resource::id(&held.tablet) != Resource::id(tablet));
    }
}

impl Dispatch<ZwpTabletToolV2, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwpTabletToolV2,
        _: zwp_tablet_tool_v2::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, pen: &ZwpTabletToolV2, (): &()) {
        state.pens.retain(|held| held.tool.id() != pen.id());
    }
}
