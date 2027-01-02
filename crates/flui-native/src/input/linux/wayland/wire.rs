//! What the seats' objects report, as plain wire events, and the one
//! assembly that turns them into owned input (see the parent module for what
//! it decides).
//!
//! The live dispatch copies each protocol event into a [`SeatWire`] — no
//! `wayland-client` type — and [`SeatAssembly::assemble`] turns it into the
//! input it delivers, each event with the window surface it is for, against
//! one [`ContactRegistry`]. A native recording of a session is the journal of
//! that registry.

#![forbid(unsafe_code)]

use std::num::NonZeroU8;

use flui_foundation::PressId;
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::keyboard::{KeyEvent, Modifiers};
use flui_platform::input::pointer::{
    MotionAcceleration, MotionDelta, PointerButton, PointerButtons, PointerEvent, PointerKind,
    ScrollDelta, ScrollInversion, ScrollPhase, ScrollPrecision, ScrollUnit, TouchpadHoldPhase,
};
use flui_platform::{EventTime, PlatformInput};
use smallvec::SmallVec;

use crate::input::assembly::{
    Assembled, ContactRegistry, ContactScroll, DecodeError, GestureComponent, GestureDelta,
    GesturePhase, GestureReading, MAX_TOUCHES, NativeCancel, NativeClock, NativeContact,
    NativeDevice, NativeReading, NativeSurface, NativeTime, PenAngles, RawSensors, ReadingAction,
    ReadingTime, ScrollPhases, ScrollReading, SwipeReading, decode, framed, is_device_change,
};
use crate::input::presses::Presses;
use crate::input::scroll::{DetentSteps, WheelAmount, wheel_step};

mod presses;

pub use presses::NamedPress;

/// The cursor of a pointer device.
pub const MOUSE: NativeContact = NativeContact(u64::MAX);
/// The pinch of a pointer device's gesture object.
pub const PINCH: NativeContact = NativeContact(u64::MAX - 1);
/// The swipe of a pointer device's gesture object.
pub const SWIPE: NativeContact = NativeContact(u64::MAX - 2);
/// The hold of a pointer device's gesture object.
pub const HOLD: NativeContact = NativeContact(u64::MAX - 3);
/// A tablet tool, the one contact of its device.
pub const TOOL: NativeContact = NativeContact(0);

/// How far a compositor's millisecond stamp may lie from the monotonic clock
/// read on arrival and still be read as a stamp on that clock.
pub const TRUSTED_SKEW_MS: i64 = 1_000;

/// When a wire event happened, as the dispatch saw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WireTime {
    /// The compositor's millisecond stamp, when the event carries one.
    pub stamp: Option<u32>,
    /// `CLOCK_MONOTONIC` in milliseconds, read on arrival.
    pub monotonic_ms: u64,
    /// The event timeline, read on arrival.
    pub arrival: EventTime,
}

impl WireTime {
    /// When an event that carries the compositor's `stamp` arrived.
    #[must_use]
    pub const fn stamped(stamp: u32, monotonic_ms: u64, arrival: EventTime) -> Self {
        Self {
            stamp: Some(stamp),
            monotonic_ms,
            arrival,
        }
    }

    /// When an event that carries no stamp arrived.
    #[must_use]
    pub const fn arrived(monotonic_ms: u64, arrival: EventTime) -> Self {
        Self {
            stamp: None,
            monotonic_ms,
            arrival,
        }
    }

    /// The reading time this is: the compositor's stamp on the monotonic
    /// clock when it lies within [`TRUSTED_SKEW_MS`] of the arrival, wrap
    /// included; the arrival otherwise.
    #[must_use]
    pub fn reading_time(self) -> ReadingTime {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the stamp is the low 32 bits of the millisecond clock"
        )]
        let offset = self
            .stamp
            .map(|stamp| i64::from(stamp.wrapping_sub(self.monotonic_ms as u32).cast_signed()));
        match (self.stamp, offset) {
            (Some(tick), Some(offset)) if offset.abs() <= TRUSTED_SKEW_MS => {
                ReadingTime::coarse(NativeTime::TickMillis {
                    tick,
                    observed_ms: self.monotonic_ms,
                })
            }
            _ => ReadingTime::epoch(self.arrival),
        }
    }
}

/// A scroll axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a wheel scrolls one of the two axes of a plane"
)]
pub enum Axis {
    /// `vertical_scroll`.
    Vertical,
    /// `horizontal_scroll`.
    Horizontal,
}

impl Axis {
    const fn index(self) -> usize {
        match self {
            Self::Vertical => 1,
            Self::Horizontal => 0,
        }
    }
}

/// What turned the axes of a pointer frame (`wl_pointer.axis_source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AxisSource {
    /// A wheel's notches, or its high-resolution steps.
    Wheel,
    /// Fingers on a touchpad: scrolls in phases, with a stop at the lift.
    Finger,
    /// A continuous device, such as a trackball's scroll mode.
    Continuous,
    /// A wheel tilted sideways.
    WheelTilt,
}

/// A `wl_pointer` event. Positions are surface-local logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum PointerWire {
    /// The pointer entered `surface`.
    Enter {
        /// The window surface.
        surface: NativeSurface,
        /// Where.
        x: f64,
        /// Where.
        y: f64,
    },
    /// The pointer left its surface.
    Leave,
    /// It moved.
    Motion {
        /// Where.
        x: f64,
        /// Where.
        y: f64,
    },
    /// A button changed: the kernel's button `code`.
    Button {
        /// `BTN_LEFT` and its kin.
        code: u32,
        /// Down rather than up.
        pressed: bool,
        /// The serial of the event.
        serial: u32,
    },
    /// An axis turned by `value` (positive scrolls toward later content).
    Axis {
        /// Which.
        axis: Axis,
        /// By how much, in surface coordinates.
        value: f64,
    },
    /// What turned the frame's axes.
    AxisSource(AxisSource),
    /// The fingers on an axis lifted.
    AxisStop(Axis),
    /// A wheel's steps, 120 to a notch.
    AxisValue120 {
        /// Which.
        axis: Axis,
        /// How far, 120 to a notch.
        value120: i32,
    },
    /// A wheel's whole notches, from a compositor without `value120`.
    AxisDiscrete {
        /// Which.
        axis: Axis,
        /// How many notches.
        discrete: i32,
    },
    /// Whether the fingers moved against an axis's scroll (natural scrolling,
    /// `wl_pointer.axis_relative_direction`, seat version 9).
    AxisRelativeDirection {
        /// Which.
        axis: Axis,
        /// The physical motion is the inverse of the axis direction.
        inverted: bool,
    },
    /// The events since the last frame belong together.
    Frame,
    /// The pointer, which the window of `surface` holds in place
    /// (`zwp_locked_pointer_v1`), moved by `dx` and `dy` unaccelerated
    /// (`zwp_relative_pointer_v1.relative_motion`): no move, its raw motion.
    RawMotion {
        /// The window surface that holds the pointer.
        surface: NativeSurface,
        /// The motion along x, unaccelerated.
        dx: f64,
        /// The motion along y, unaccelerated.
        dy: f64,
    },
}

/// A `wl_touch` event.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum TouchWire {
    /// Touch `id` went down on `surface`.
    Down {
        /// The window surface.
        surface: NativeSurface,
        /// The touch.
        id: i32,
        /// Where.
        x: f64,
        /// Where.
        y: f64,
        /// The serial of the event.
        serial: u32,
    },
    /// Touch `id` lifted.
    Up {
        /// The touch.
        id: i32,
    },
    /// Touch `id` moved.
    Motion {
        /// The touch.
        id: i32,
        /// Where.
        x: f64,
        /// Where.
        y: f64,
    },
    /// Touch `id`'s contact ellipse.
    Shape {
        /// The touch.
        id: i32,
        /// The major axis, in surface coordinates.
        major: f64,
        /// The minor axis, in surface coordinates.
        minor: f64,
    },
    /// The touches since the last frame changed together.
    Frame,
    /// The compositor took every touch of the device.
    Cancel,
}

/// A tablet tool's event (`zwp_tablet_tool_v2`); a frame closes each set.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum ToolWire {
    /// The tool came into range over `surface`.
    ProximityIn {
        /// The window surface.
        surface: NativeSurface,
    },
    /// It left range.
    ProximityOut,
    /// Its tip touched.
    Down {
        /// The serial of the event.
        serial: u32,
    },
    /// Its tip lifted.
    Up,
    /// It moved.
    Motion {
        /// Where.
        x: f64,
        /// Where.
        y: f64,
    },
    /// Its pressure, `0` to `65535`.
    Pressure(u32),
    /// Its hover distance above the surface, `0` to `65535`.
    Distance(u32),
    /// Its tilt in degrees.
    Tilt {
        /// Toward positive x.
        x: f64,
        /// Toward positive y.
        y: f64,
    },
    /// Its rotation in degrees, clockwise.
    Rotation(f64),
    /// An airbrush's finger slider, `-65535` to `65535`.
    Slider(i32),
    /// A button on the tool changed: the kernel's button `code`.
    Button {
        /// `BTN_STYLUS` and its kin.
        code: u32,
        /// Down rather than up.
        pressed: bool,
    },
    /// The events since the last frame happened together, at the frame's
    /// time.
    Frame,
}

/// A pinch's event (`zwp_pointer_gesture_pinch_v1`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum PinchWire {
    /// A pinch began over `surface`.
    Begin {
        /// The window surface.
        surface: NativeSurface,
    },
    /// It changed.
    Update {
        /// The fingers' centre moved by this much.
        dx: f64,
        /// The fingers' centre moved by this much.
        dy: f64,
        /// The scale since the pinch began.
        scale: f64,
        /// Degrees, clockwise, since the last update.
        rotation: f64,
    },
    /// It ended, or the compositor cancelled it.
    End {
        /// Cancelled rather than ended.
        cancelled: bool,
    },
}

/// A swipe's event (`zwp_pointer_gesture_swipe_v1`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum SwipeWire {
    /// A swipe of `fingers` began over `surface`.
    Begin {
        /// The window surface.
        surface: NativeSurface,
        /// How many fingers swipe.
        fingers: u32,
    },
    /// The fingers' centre moved by this much, in surface coordinates.
    Update {
        /// Horizontally.
        dx: f64,
        /// Vertically.
        dy: f64,
    },
    /// It ended, or the compositor cancelled it.
    End {
        /// Cancelled rather than ended.
        cancelled: bool,
    },
}

/// A hold's event (`zwp_pointer_gesture_hold_v1`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum HoldWire {
    /// Fingers came to rest over `surface`.
    Begin {
        /// The window surface.
        surface: NativeSurface,
    },
    /// They lifted, or started another gesture (`cancelled`).
    End {
        /// Cancelled rather than ended.
        cancelled: bool,
    },
}

/// A seat, by a key minted when the input bound it: a `wl_seat` global's
/// name can be announced again for another seat after its removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeatKey(pub u64);

/// What one seat object reported.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a mirror of the protocol's events, decoded arm by arm, and a `_` arm would drop input"
)]
pub enum SeatEvent {
    /// A device of `seat` came: a pointer, a touchscreen or a tablet tool.
    DeviceAdded {
        /// Its label.
        device: NativeDevice,
        /// What it is.
        kind: PointerKind,
        /// The seat it belongs to, whose keyboard's modifiers its readings
        /// carry and whose removal removes it.
        seat: SeatKey,
    },
    /// A device went.
    DeviceRemoved {
        /// Its label.
        device: NativeDevice,
    },
    /// A pointer's event.
    Pointer {
        /// The pointer.
        device: NativeDevice,
        /// What it said.
        event: PointerWire,
    },
    /// A touchscreen's event.
    Touch {
        /// The touchscreen.
        device: NativeDevice,
        /// What it said.
        event: TouchWire,
    },
    /// A tablet tool's event.
    Tool {
        /// The tool.
        device: NativeDevice,
        /// What kind of tool it is.
        kind: PointerKind,
        /// What it said.
        event: ToolWire,
    },
    /// A pinch's event.
    Pinch {
        /// The gesture object.
        device: NativeDevice,
        /// The pointer it belongs to, whose cursor is its focal point.
        pointer: NativeDevice,
        /// What it said.
        event: PinchWire,
    },
    /// A swipe's event.
    Swipe {
        /// The gesture objects' device.
        device: NativeDevice,
        /// The pointer it belongs to, whose cursor stays where the swipe began.
        pointer: NativeDevice,
        /// What it said.
        event: SwipeWire,
    },
    /// A hold's event.
    Hold {
        /// The gesture objects' device.
        device: NativeDevice,
        /// The pointer it belongs to, whose cursor is where the fingers rest.
        pointer: NativeDevice,
        /// What it said.
        event: HoldWire,
    },
    /// The modifiers of `seat`'s keyboard changed.
    Modifiers {
        /// The seat.
        seat: SeatKey,
        /// What its keyboard holds.
        modifiers: Modifiers,
    },
    /// `seat`'s keyboard left its window: the modifiers it held no longer
    /// reach the window, whose next readings carry none until the compositor
    /// tells them again, as the keyboard returns or before it does.
    KeyboardLeft(SeatKey),
    /// The compositor removed `seat`: every device of it goes, the
    /// sequences its devices held open ending as removed.
    SeatRemoved(SeatKey),
    /// The window of `surface` closed: what it held open ends unheard.
    SurfaceGone(NativeSurface),
}

/// One wire event, with when it happened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeatWire {
    /// When.
    pub time: WireTime,
    /// What.
    pub event: SeatEvent,
}

/// Where an assembled input goes.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an input goes to one window or to every window"
)]
pub enum InputRoute {
    /// To the window of a surface.
    To(NativeSurface, PlatformInput),
    /// To every window: a device came or went.
    Everywhere(PlatformInput),
}

impl InputRoute {
    /// Where `input`, from a reading of `surface`, goes: a device the reading
    /// brought (a touchpad's, at its first pinch) is every window's to hear
    /// of.
    fn from_surface(surface: NativeSurface, input: PlatformInput) -> Self {
        if is_device_change(&input) {
            Self::Everywhere(input)
        } else {
            Self::To(surface, input)
        }
    }
}

/// The owned button the kernel's button `code` is (`BTN_LEFT` and its kin,
/// `linux/input-event-codes.h`). Buttons past the five named ones share the
/// vocabulary's non-actuating band, 26 codes to a turn.
#[must_use]
pub fn button_of(code: u32) -> PointerButton {
    const BTN_LEFT: u32 = 0x110;
    match code {
        BTN_LEFT => PointerButton::PRIMARY,
        // BTN_RIGHT, and BTN_STYLUS, a pen's barrel button.
        0x111 | 0x14b => PointerButton::SECONDARY,
        // BTN_MIDDLE, and BTN_STYLUS2.
        0x112 | 0x14c => PointerButton::AUXILIARY,
        // BTN_SIDE and BTN_BACK.
        0x113 | 0x116 => PointerButton::BACK,
        // BTN_EXTRA and BTN_FORWARD.
        0x114 | 0x115 => PointerButton::FORWARD,
        other => {
            let band = u8::try_from(other.wrapping_sub(BTN_LEFT) % 26)
                .expect("BUG: a remainder of 26 fits a byte");
            PointerButton::try_from(7 + band)
                .expect("BUG: a vendor button maps into the non-actuating 7..=32 band")
        }
    }
}

/// A pointer and what its current frame gathered.
#[derive(Debug, Clone)]
struct PointerState {
    device: NativeDevice,
    surface: Option<NativeSurface>,
    position: (f64, f64),
    axes: AxisFrame,
    /// A finger scroll is open.
    fingers: bool,
    /// Whether its scrolls run against the fingers, as the compositor last said
    /// (`Unknown` before seat version 9).
    inversion: ScrollInversion,
}

/// The axis events of one pointer frame.
#[derive(Debug, Clone, Copy, Default)]
struct AxisFrame {
    source: Option<AxisSource>,
    /// Horizontal, vertical.
    values: [f64; 2],
    value120: [Option<i32>; 2],
    discrete: [Option<i32>; 2],
    /// Whether each axis's motion was inverted from the fingers', when the
    /// compositor says.
    inverted: [Option<bool>; 2],
    stopped: bool,
    turned: bool,
    time: Option<WireTime>,
}

/// One touch of a frame.
#[derive(Debug, Clone, Copy)]
struct TouchStep {
    id: i32,
    action: ReadingAction,
    position: Option<(f64, f64)>,
    time: WireTime,
    /// The serial of a touch that went down.
    serial: Option<u32>,
}

/// A touchscreen: its open touches and the frame it is gathering.
#[derive(Debug, Clone, Default)]
struct TouchState {
    device: Option<NativeDevice>,
    /// The surface each open touch went down on.
    open: Vec<(i32, NativeSurface)>,
    steps: Vec<TouchStep>,
    shapes: Vec<(i32, (f64, f64))>,
}

/// The steps a touchscreen's frame gathers before it is delivered unclosed:
/// every held touch moving several times over.
const MAX_TOUCH_STEPS: usize = MAX_TOUCHES * 8;

impl TouchState {
    fn is_open(&self, id: i32) -> bool {
        self.open.iter().any(|(open, _)| *open == id)
    }

    /// The touches still down once the gathered frame's lifts are delivered.
    fn held(&self) -> usize {
        let lifting = self
            .steps
            .iter()
            .filter(|step| matches!(step.action, ReadingAction::Release(_)))
            .count();
        self.open.len().saturating_sub(lifting)
    }
}

/// What a tablet tool's current frame gathered.
#[derive(Debug, Clone, Default)]
struct ToolFrame {
    entered: Option<NativeSurface>,
    left: bool,
    /// The serial of the tip's touch.
    down: Option<u32>,
    up: bool,
    moved: bool,
    /// Every button change of the frame, in order: none is dropped, so none
    /// is left held.
    buttons: SmallVec<[(u32, bool); 4]>,
}

/// The button changes a tablet frame gathers before it is delivered unclosed:
/// a pen has two or three buttons and a frame changes each once, so this is
/// many frames' worth.
const MAX_FRAME_BUTTONS: usize = 32;

/// A tablet tool: where it is, what its axes hold, and its frame.
#[derive(Debug, Clone)]
struct ToolState {
    device: NativeDevice,
    surface: Option<NativeSurface>,
    position: (f64, f64),
    sensors: RawSensors,
    frame: ToolFrame,
}

/// A pinch in progress.
#[derive(Debug, Clone, Copy)]
struct PinchState {
    device: NativeDevice,
    surface: NativeSurface,
    focal: (f64, f64),
    scale: f64,
}

/// A swipe or a hold in progress: where the cursor rests while it lasts.
#[derive(Debug, Clone, Copy)]
struct RestingState {
    device: NativeDevice,
    surface: NativeSurface,
    at: (f64, f64),
}

/// A swipe in progress, with its finger count.
#[derive(Debug, Clone, Copy)]
struct SwipeState {
    resting: RestingState,
    fingers: NonZeroU8,
}

/// The seats' input as one assembly: the registry every reading is decoded
/// against, the scroll phases, and what each device's frame gathered.
#[derive(Debug)]
pub struct SeatAssembly {
    contacts: ContactRegistry,
    scrolling: ScrollPhases,
    /// The seat of each device announced.
    seats: Vec<(NativeDevice, SeatKey)>,
    /// What each seat's keyboard holds, while it is in a window.
    modifiers: Vec<(SeatKey, Modifiers)>,
    pointers: Vec<PointerState>,
    touches: Vec<TouchState>,
    tools: Vec<ToolState>,
    pinches: Vec<PinchState>,
    swipes: Vec<SwipeState>,
    holds: Vec<RestingState>,
    /// Where on a surface the page it shows starts, for one that starts past the corner: a
    /// popup, whose surface has room for its shadow.
    corners: Vec<(NativeSurface, (f64, f64))>,
    /// What the compositor knows the newest presses by.
    presses: Presses<NamedPress>,
}

/// The output of one wire event.
type Out = SmallVec<[InputRoute; 2]>;

impl SeatAssembly {
    /// An assembly stamping readings on `clock`, whose pointers' cursors take
    /// pointer identity one.
    #[must_use]
    pub fn new(clock: NativeClock) -> Self {
        Self {
            contacts: ContactRegistry::new(clock).with_reserved_contact(MOUSE),
            scrolling: ScrollPhases::default(),
            seats: Vec::new(),
            modifiers: Vec::new(),
            pointers: Vec::new(),
            touches: Vec::new(),
            tools: Vec::new(),
            pinches: Vec::new(),
            swipes: Vec::new(),
            holds: Vec::new(),
            corners: Vec::new(),
            presses: Presses::default(),
        }
    }

    /// Points on `surface` count from `corner` of it, in its logical pixels, until it goes.
    pub fn set_surface_origin(&mut self, surface: NativeSurface, corner: (f64, f64)) {
        self.corners.retain(|(held, _)| *held != surface);
        self.corners.push((surface, corner));
    }

    /// `reading` at the point `(x, y)` of its surface.
    fn at(&self, reading: NativeReading, (x, y): (f64, f64)) -> NativeReading {
        let corner = self
            .corners
            .iter()
            .find(|(held, _)| *held == reading.surface);
        let (left, top) = corner.map_or((0.0, 0.0), |(_, corner)| *corner);
        reading.at_logical(x - left, y - top)
    }

    /// The seat and the serial of `press`, while it is one of the newest.
    #[must_use]
    pub fn press_named(&self, press: PressId) -> Option<NamedPress> {
        self.presses.named(press)
    }

    /// The kinds of the devices present.
    #[must_use]
    pub fn present(&self) -> PointerKindSet {
        self.contacts.devices().present()
    }

    /// The input `wire` assembles into, each for its window or for every
    /// window.
    pub fn assemble(&mut self, wire: SeatWire) -> Vec<InputRoute> {
        let time = wire.time;
        let out = match wire.event {
            SeatEvent::DeviceAdded { device, kind, seat } => {
                self.seats.retain(|(held, _)| *held != device);
                self.seats.push((device, seat));
                self.device_added(device, kind, time)
            }
            SeatEvent::DeviceRemoved { device } => self.device_removed(device, time),
            SeatEvent::Pointer { device, event } => self.pointer(device, event, time),
            SeatEvent::Touch { device, event } => self.touch(device, event, time),
            SeatEvent::Tool {
                device,
                kind,
                event,
            } => self.tool(device, kind, event, time),
            SeatEvent::Pinch {
                device,
                pointer,
                event,
            } => self.pinch(device, pointer, event, time),
            SeatEvent::Swipe {
                device,
                pointer,
                event,
            } => self.swipe(device, pointer, event, time),
            SeatEvent::Hold {
                device,
                pointer,
                event,
            } => self.hold(device, pointer, event, time),
            SeatEvent::Modifiers { seat, modifiers } => {
                self.modifiers.retain(|(held, _)| *held != seat);
                self.modifiers.push((seat, modifiers));
                Out::new()
            }
            SeatEvent::KeyboardLeft(seat) => {
                self.presses.keyboard_left(|named| named.seat == seat);
                self.modifiers.retain(|(held, _)| *held != seat);
                Out::new()
            }
            SeatEvent::SeatRemoved(seat) => {
                self.presses.retain(|named| named.seat != seat);
                self.modifiers.retain(|(held, _)| *held != seat);
                // Each removal drops the device from the seats, so the next
                // device of the seat is the first left.
                let mut out = Out::new();
                while let Some(device) = self
                    .seats
                    .iter()
                    .find(|(_, held)| *held == seat)
                    .map(|(device, _)| *device)
                {
                    out.extend(self.device_removed(device, time));
                }
                out
            }
            SeatEvent::SurfaceGone(surface) => {
                self.surface_gone(surface, time);
                Out::new()
            }
        };
        out.into_vec()
    }

    /// What the keyboard of `device`'s seat holds; none for a device of no
    /// seat announced, or of one the compositor told none since its keyboard
    /// left a window.
    fn modifiers_of(&self, device: NativeDevice) -> Modifiers {
        self.seats
            .iter()
            .find(|(held, _)| *held == device)
            .and_then(|(_, seat)| self.modifiers.iter().find(|(held, _)| held == seat))
            .map_or(Modifiers::NONE, |(_, modifiers)| *modifiers)
    }

    /// `event` of the key `code` of `seat`, with its press (`Presses::of_key`), as the compositor
    /// reports it by `serial`.
    pub fn press_of_key(
        &mut self,
        (seat, code): (SeatKey, u32),
        serial: u32,
        event: KeyEvent,
    ) -> KeyEvent {
        let by = |named: &NamedPress| named.seat == seat;
        let minted = || self.contacts.key_pressed();
        (self.presses).of_key(code, event, NamedPress { seat, serial }, by, minted)
    }

    /// `time` on the event timeline, as the readings are stamped.
    #[must_use]
    pub fn stamp(&self, time: WireTime) -> EventTime {
        self.contacts
            .stamp(time.reading_time())
            .unwrap_or(time.arrival)
    }

    /// Decode `reading`, routed to its surface. A reading that fails ends its
    /// contact with the cancel the failure carries.
    fn decode(&mut self, reading: &NativeReading, out: &mut Out) {
        let surface = reading.surface;
        let inputs = decode(&mut self.contacts, reading).unwrap_or_else(|error| {
            tracing::debug!(%error, "a Wayland reading was not assembled");
            DecodeError::into_inputs(error)
        });
        out.extend(
            inputs
                .into_iter()
                .map(|input| InputRoute::from_surface(surface, input)),
        );
    }

    /// Decode the press `reading`, which the event of `serial` reported, and keep the serial for
    /// what the press opens.
    fn decode_press(&mut self, reading: &NativeReading, serial: u32, out: &mut Out) {
        let before = out.len();
        self.decode(reading, out);
        if let Some(seat) = reading.device.and_then(|device| self.seat_of(device)) {
            let named = NamedPress { seat, serial };
            self.presses.name(presses::inputs(&out[before..]), named);
        }
    }

    /// The seat `device` was announced on.
    fn seat_of(&self, device: NativeDevice) -> Option<SeatKey> {
        let mut seats = self.seats.iter();
        seats
            .find(|(held, _)| *held == device)
            .map(|(_, seat)| *seat)
    }

    fn device_added(&mut self, device: NativeDevice, kind: PointerKind, time: WireTime) -> Out {
        let time = self.stamp(time);
        self.contacts
            .add_device(device, kind, time)
            .map(|added| {
                InputRoute::Everywhere(PlatformInput::Pointer(PointerEvent::DeviceAdded(added)))
            })
            .into_iter()
            .collect()
    }

    fn device_removed(&mut self, device: NativeDevice, time: WireTime) -> Out {
        let time = self.stamp(time);
        self.scrolling.remove_device(device);
        self.pointers.retain(|pointer| pointer.device != device);
        self.touches.retain(|touch| touch.device != Some(device));
        self.tools.retain(|tool| tool.device != device);
        self.pinches.retain(|pinch| pinch.device != device);
        self.swipes.retain(|swipe| swipe.resting.device != device);
        self.holds.retain(|hold| hold.device != device);
        self.seats.retain(|(held, _)| *held != device);
        let (ended, removed) = self.contacts.remove_device(device, time);
        let mut out: Out = ended
            .into_iter()
            .map(|(surface, input)| InputRoute::To(surface, input))
            .collect();
        out.extend(removed.map(|removed| {
            InputRoute::Everywhere(PlatformInput::Pointer(PointerEvent::DeviceRemoved(removed)))
        }));
        out
    }

    fn surface_gone(&mut self, surface: NativeSurface, time: WireTime) {
        let time = self.stamp(time);
        // The window or the popup is gone: what its contacts end with reaches no one.
        let _ended = self
            .contacts
            .cancel_surface(surface, time, NativeCancel::FocusLost);
        self.scrolling.cancel_surface(surface);
        for pointer in &mut self.pointers {
            if pointer.surface == Some(surface) {
                pointer.surface = None;
                pointer.fingers = false;
                pointer.axes = AxisFrame::default();
            }
        }
        for touch in &mut self.touches {
            touch.open.retain(|(_, open)| *open != surface);
        }
        for tool in &mut self.tools {
            if tool.surface == Some(surface) {
                tool.surface = None;
                tool.sensors = RawSensors::default();
            }
        }
        self.pinches.retain(|pinch| pinch.surface != surface);
        self.swipes.retain(|swipe| swipe.resting.surface != surface);
        self.holds.retain(|hold| hold.surface != surface);
        self.corners.retain(|(held, _)| *held != surface);
    }

    // ---- Pointers -------------------------------------------------------

    fn pointer_state(&mut self, device: NativeDevice) -> &mut PointerState {
        entry(
            &mut self.pointers,
            |state| state.device == device,
            || PointerState {
                device,
                surface: None,
                position: (0.0, 0.0),
                axes: AxisFrame::default(),
                fingers: false,
                inversion: ScrollInversion::Unknown,
            },
        )
    }

    fn mouse_reading(
        &self,
        device: NativeDevice,
        surface: NativeSurface,
        action: ReadingAction,
        time: WireTime,
    ) -> NativeReading {
        NativeReading::new(MOUSE, PointerKind::Mouse, action, time.reading_time())
            .on(surface)
            .from_device(device)
            .with_modifiers(self.modifiers_of(device))
    }

    fn pointer(&mut self, device: NativeDevice, event: PointerWire, time: WireTime) -> Out {
        let mut out = Out::new();
        match event {
            PointerWire::Enter { surface, x, y } => {
                let state = self.pointer_state(device);
                state.surface = Some(surface);
                state.position = (x, y);
                state.fingers = false;
                let reading = self.mouse_reading(device, surface, ReadingAction::Enter, time);
                let reading = self.at(reading, (x, y));
                self.decode(&reading, &mut out);
            }
            PointerWire::Leave => {
                let state = self.pointer_state(device);
                let Some(surface) = state.surface.take() else {
                    return out;
                };
                let fingers = std::mem::take(&mut state.fingers);
                state.axes = AxisFrame::default();
                if fingers {
                    self.finger_step(
                        device,
                        surface,
                        GesturePhase::Cancelled,
                        [0.0; 2],
                        time,
                        &mut out,
                    );
                }
                // The compositor took the pointer mid-press: no release comes.
                let held = self
                    .contacts
                    .buttons(surface, Some(device), MOUSE)
                    .is_some_and(|held| held != PointerButtons::NONE);
                if held {
                    let cancel = self.mouse_reading(
                        device,
                        surface,
                        ReadingAction::Cancel(NativeCancel::CaptureLost),
                        time,
                    );
                    self.decode(&cancel, &mut out);
                }
                let reading = self.mouse_reading(device, surface, ReadingAction::Leave, time);
                self.decode(&reading, &mut out);
            }
            PointerWire::Motion { x, y } => {
                let state = self.pointer_state(device);
                state.position = (x, y);
                let Some(surface) = state.surface else {
                    return out;
                };
                let reading = self.mouse_reading(device, surface, ReadingAction::Move, time);
                let reading = self.at(reading, (x, y));
                self.decode(&reading, &mut out);
            }
            PointerWire::Button {
                code,
                pressed,
                serial,
            } => {
                let Some(surface) = self.pointer_state(device).surface else {
                    return out;
                };
                let button = button_of(code);
                let action = if pressed {
                    ReadingAction::Press(button)
                } else {
                    ReadingAction::Release(button)
                };
                let reading = self.mouse_reading(device, surface, action, time);
                if pressed {
                    self.decode_press(&reading, serial, &mut out);
                } else {
                    self.decode(&reading, &mut out);
                }
            }
            PointerWire::Axis { axis, value } => {
                let axes = &mut self.pointer_state(device).axes;
                axes.values[axis.index()] += value;
                axes.turned = true;
                axes.time = Some(time);
            }
            PointerWire::AxisSource(source) => {
                self.pointer_state(device).axes.source = Some(source);
            }
            PointerWire::AxisStop(_) => {
                let axes = &mut self.pointer_state(device).axes;
                axes.stopped = true;
                axes.time.get_or_insert(time);
            }
            PointerWire::AxisValue120 { axis, value120 } => {
                let axes = &mut self.pointer_state(device).axes;
                let held = axes.value120[axis.index()].get_or_insert(0);
                *held = held.saturating_add(value120);
            }
            PointerWire::AxisDiscrete { axis, discrete } => {
                let axes = &mut self.pointer_state(device).axes;
                let held = axes.discrete[axis.index()].get_or_insert(0);
                *held = held.saturating_add(discrete);
            }
            PointerWire::AxisRelativeDirection { axis, inverted } => {
                self.pointer_state(device).axes.inverted[axis.index()] = Some(inverted);
            }
            PointerWire::Frame => self.axis_frame(device, time, &mut out),
            // The contact keeps its resting place: no move goes with it.
            PointerWire::RawMotion { surface, dx, dy } => {
                let Ok(delta) = MotionDelta::try_new(dx, dy) else {
                    return out;
                };
                out.extend(
                    self.contacts
                        .raw_motion(
                            surface,
                            Some(device),
                            MOUSE,
                            time.reading_time(),
                            delta,
                            MotionAcceleration::None,
                        )
                        .map(|input| InputRoute::from_surface(surface, input)),
                );
            }
        }
        out
    }

    /// The scroll a pointer frame's axes make.
    fn axis_frame(&mut self, device: NativeDevice, time: WireTime, out: &mut Out) {
        let state = self.pointer_state(device);
        let axes = std::mem::take(&mut state.axes);
        // Each axis event of a version 9 seat comes with its direction; a frame
        // that only stops a scroll keeps the direction it ran in. The vertical
        // axis speaks for the frame when both turned.
        if let Some(inverted) =
            axes.inverted[Axis::Vertical.index()].or(axes.inverted[Axis::Horizontal.index()])
        {
            state.inversion = if inverted {
                ScrollInversion::InvertedFromDevice
            } else {
                ScrollInversion::FromDevice
            };
        }
        let Some(surface) = state.surface else {
            return;
        };
        let time = axes.time.unwrap_or(time);
        match axes.source {
            Some(AxisSource::Finger) => {
                if axes.turned {
                    let phase = if self.pointer_state(device).fingers {
                        GesturePhase::Changed
                    } else {
                        GesturePhase::Began
                    };
                    self.pointer_state(device).fingers = true;
                    self.finger_step(device, surface, phase, axes.values, time, out);
                }
                if axes.stopped && std::mem::take(&mut self.pointer_state(device).fingers) {
                    self.finger_step(device, surface, GesturePhase::Ended, [0.0; 2], time, out);
                }
            }
            None if axes.stopped && std::mem::take(&mut self.pointer_state(device).fingers) => {
                self.finger_step(device, surface, GesturePhase::Ended, [0.0; 2], time, out);
            }
            Some(AxisSource::Continuous) if axes.turned => {
                let step = precise_step(None, axes.values);
                self.scroll(device, surface, None, step, time, out);
            }
            Some(AxisSource::Wheel | AxisSource::WheelTilt) | None
                if axes.turned
                    || axes.value120.iter().any(Option::is_some)
                    || axes.discrete.iter().any(Option::is_some) =>
            {
                self.scroll(device, surface, None, wheel(&axes), time, out);
            }
            _ => {}
        }
    }

    fn finger_step(
        &mut self,
        device: NativeDevice,
        surface: NativeSurface,
        phase: GesturePhase,
        values: [f64; 2],
        time: WireTime,
        out: &mut Out,
    ) {
        let phase =
            self.scrolling
                .phase(surface, Some(device), ScrollReading::fingers(phase, true));
        let step = precise_step(phase, values);
        self.scroll(device, surface, phase, step, time, out);
    }

    /// Delivers `step` in `phase`; `None` is an amount that was no step.
    fn scroll(
        &self,
        device: NativeDevice,
        surface: NativeSurface,
        phase: Option<ScrollPhase>,
        step: Option<(ScrollDelta, ScrollPrecision)>,
        time: WireTime,
        out: &mut Out,
    ) {
        let Some((delta, precision)) = step else {
            return;
        };
        let reading = ContactScroll {
            surface,
            device: Some(device),
            contact: MOUSE,
            position: None,
            phase,
            delta,
            precision,
            inversion: self
                .pointers
                .iter()
                .find(|state| state.device == device)
                .map_or(ScrollInversion::Unknown, |state| state.inversion),
            time: self.stamp(time),
            modifiers: self.modifiers_of(device),
        };
        if let Some(input) = self.contacts.scroll(&reading) {
            out.push(InputRoute::To(surface, input));
        }
    }

    // ---- Touch ----------------------------------------------------------

    fn touch_state(&mut self, device: NativeDevice) -> &mut TouchState {
        entry(
            &mut self.touches,
            |state| state.device == Some(device),
            || TouchState {
                device: Some(device),
                ..TouchState::default()
            },
        )
    }

    fn touch(&mut self, device: NativeDevice, event: TouchWire, time: WireTime) -> Out {
        let mut out = Out::new();
        // A frame the compositor never closes is delivered in parts rather
        // than gathered without end.
        if self.touch_state(device).steps.len() >= MAX_TOUCH_STEPS {
            self.touch_frame(device, &mut out);
        }
        let state = self.touch_state(device);
        match event {
            TouchWire::Down {
                surface,
                id,
                x,
                y,
                serial,
            } => {
                if !state.is_open(id) && state.held() >= MAX_TOUCHES {
                    tracing::debug!(id, "a Wayland touch past {MAX_TOUCHES} held was refused");
                    return out;
                }
                state.open.retain(|(open, _)| *open != id);
                state.open.push((id, surface));
                state.steps.push(TouchStep {
                    id,
                    action: ReadingAction::Press(PointerButton::PRIMARY),
                    position: Some((x, y)),
                    time,
                    serial: Some(serial),
                });
            }
            // A touch that is not open was refused or has ended: its steps
            // would find no surface.
            TouchWire::Up { id } if state.is_open(id) => state.steps.push(TouchStep {
                id,
                action: ReadingAction::Release(PointerButton::PRIMARY),
                position: None,
                time,
                serial: None,
            }),
            TouchWire::Motion { id, x, y } if state.is_open(id) => state.steps.push(TouchStep {
                id,
                action: ReadingAction::Move,
                position: Some((x, y)),
                time,
                serial: None,
            }),
            TouchWire::Shape { id, major, minor } if state.is_open(id) => {
                state.shapes.retain(|(shaped, _)| *shaped != id);
                state.shapes.push((id, (major, minor)));
            }
            TouchWire::Up { .. } | TouchWire::Motion { .. } | TouchWire::Shape { .. } => {}
            TouchWire::Frame => self.touch_frame(device, &mut out),
            TouchWire::Cancel => {
                self.touch_frame(device, &mut out);
                let open = std::mem::take(&mut self.touch_state(device).open);
                for (id, surface) in open {
                    let reading = touch_reading(
                        device,
                        surface,
                        id,
                        ReadingAction::Cancel(NativeCancel::Platform),
                        time,
                    )
                    .with_modifiers(self.modifiers_of(device));
                    self.decode(&reading, &mut out);
                }
            }
        }
        out
    }

    /// The touches a frame closed, as one pointer frame per surface.
    fn touch_frame(&mut self, device: NativeDevice, out: &mut Out) {
        let state = self.touch_state(device);
        let steps = std::mem::take(&mut state.steps);
        let shapes = std::mem::take(&mut state.shapes);
        let mut per_surface: Vec<(NativeSurface, Vec<Assembled>)> = Vec::new();
        for step in steps {
            let state = self.touch_state(device);
            let Some(surface) = state
                .open
                .iter()
                .find(|(id, _)| *id == step.id)
                .map(|(_, surface)| *surface)
            else {
                continue;
            };
            if matches!(step.action, ReadingAction::Release(_)) {
                state.open.retain(|(id, _)| *id != step.id);
            }
            let mut reading = touch_reading(device, surface, step.id, step.action, step.time)
                .with_modifiers(self.modifiers_of(device));
            if let Some((x, y)) = step.position {
                reading = self.at(reading, (x, y));
            }
            if let Some((_, size)) = shapes.iter().find(|(id, _)| *id == step.id) {
                reading = reading.with_sensors(RawSensors {
                    contact_size: Some(*size),
                    ..RawSensors::default()
                });
            }
            let assembled = decode(&mut self.contacts, &reading).unwrap_or_else(|error| {
                tracing::debug!(%error, "a Wayland touch was not assembled");
                DecodeError::into_inputs(error)
            });
            if let Some((serial, seat)) = step.serial.zip(self.seat_of(device)) {
                self.presses.name(&assembled, NamedPress { seat, serial });
            }
            match per_surface.iter_mut().find(|(held, _)| *held == surface) {
                Some((_, frame)) => frame.push(assembled),
                None => per_surface.push((surface, vec![assembled])),
            }
        }
        for (surface, frame) in per_surface {
            out.extend(
                framed(frame)
                    .into_iter()
                    .map(|input| InputRoute::from_surface(surface, input)),
            );
        }
    }

    // ---- Tablet tools ---------------------------------------------------

    fn tool_state(&mut self, device: NativeDevice) -> &mut ToolState {
        entry(
            &mut self.tools,
            |state| state.device == device,
            || ToolState {
                device,
                surface: None,
                position: (0.0, 0.0),
                sensors: RawSensors::default(),
                frame: ToolFrame::default(),
            },
        )
    }

    fn tool(
        &mut self,
        device: NativeDevice,
        kind: PointerKind,
        event: ToolWire,
        time: WireTime,
    ) -> Out {
        let mut out = Out::new();
        let state = self.tool_state(device);
        let frame = &mut state.frame;
        match event {
            ToolWire::ProximityIn { surface } => frame.entered = Some(surface),
            ToolWire::ProximityOut => frame.left = true,
            ToolWire::Down { serial } => frame.down = Some(serial),
            ToolWire::Up => frame.up = true,
            ToolWire::Motion { x, y } => {
                state.position = (x, y);
                frame.moved = true;
            }
            ToolWire::Pressure(pressure) => {
                state.sensors.pressure = Some(f64::from(pressure) / 65_535.0);
                frame.moved = true;
            }
            ToolWire::Distance(distance) => {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "16-bit tablet distance normalized to [0, 1]"
                )]
                {
                    state.sensors.hover_distance =
                        Some((f64::from(distance.min(65_535)) / 65_535.0) as f32);
                }
                frame.moved = true;
            }
            ToolWire::Tilt { x, y } => {
                state.sensors.angles = Some(PenAngles::TiltDegrees { x, y });
                frame.moved = true;
            }
            ToolWire::Rotation(degrees) => {
                state.sensors.twist_degrees = Some(degrees.rem_euclid(360.0));
                frame.moved = true;
            }
            ToolWire::Slider(position) => {
                state.sensors.tangential_pressure = Some(f64::from(position) / 65_535.0);
                frame.moved = true;
            }
            ToolWire::Button { code, pressed } => {
                // A frame the compositor never closes is delivered in parts
                // rather than gathered without end.
                if frame.buttons.len() >= MAX_FRAME_BUTTONS {
                    self.tool_frame(device, kind, time, &mut out);
                }
                self.tool_state(device).frame.buttons.push((code, pressed));
            }
            ToolWire::Frame => self.tool_frame(device, kind, time, &mut out),
        }
        out
    }

    /// The readings a tool's frame makes, in the order the module docs give.
    fn tool_frame(
        &mut self,
        device: NativeDevice,
        kind: PointerKind,
        time: WireTime,
        out: &mut Out,
    ) {
        let state = self.tool_state(device);
        let frame = std::mem::take(&mut state.frame);
        if let Some(surface) = frame.entered {
            state.surface = Some(surface);
        }
        let (surface, (x, y), sensors) = (state.surface, state.position, state.sensors);
        let Some(surface) = surface else {
            return;
        };
        if frame.left {
            let state = self.tool_state(device);
            state.surface = None;
            state.sensors = RawSensors::default();
        }
        let reading = |action| {
            NativeReading::new(TOOL, kind, action, time.reading_time())
                .on(surface)
                .from_device(device)
                .with_modifiers(self.modifiers_of(device))
                .with_sensors(sensors.normalize_driver_readings())
        };
        // Each press with the serial it was reported by.
        let mut readings: SmallVec<[(NativeReading, Option<u32>); 6]> = SmallVec::new();
        if frame.entered.is_some() {
            readings.push((self.at(reading(ReadingAction::Enter), (x, y)), None));
        }
        if let Some(serial) = frame.down {
            let press = reading(ReadingAction::Press(PointerButton::PRIMARY));
            readings.push((self.at(press, (x, y)), Some(serial)));
        } else if frame.moved {
            readings.push((self.at(reading(ReadingAction::Move), (x, y)), None));
        }
        for (code, pressed) in frame.buttons {
            let button = button_of(code);
            let action = if pressed {
                ReadingAction::Press(button)
            } else {
                ReadingAction::Release(button)
            };
            // No press begins with one: a pen presses with its tip.
            readings.push((reading(action), None));
        }
        if frame.up {
            let lift = reading(ReadingAction::Release(PointerButton::PRIMARY));
            readings.push((lift, None));
        }
        if frame.left {
            readings.push((reading(ReadingAction::Leave), None));
        }
        for (reading, serial) in &readings {
            match serial {
                Some(serial) => self.decode_press(reading, *serial, out),
                None => self.decode(reading, out),
            }
        }
    }

    // ---- Gestures -------------------------------------------------------

    /// A gesture of `pointer`'s gesture objects (`device`) begins: the
    /// objects are the pointer's seat's, so that seat's removal ends the
    /// gesture too. Returns where the pointer's cursor is.
    fn gesture_begins(&mut self, device: NativeDevice, pointer: NativeDevice) -> (f64, f64) {
        if let Some(seat) = self
            .seats
            .iter()
            .find(|(held, _)| *held == pointer)
            .map(|(_, seat)| *seat)
        {
            self.seats.retain(|(held, _)| *held != device);
            self.seats.push((device, seat));
        }
        self.pointers
            .iter()
            .find(|state| state.device == pointer)
            .map_or((0.0, 0.0), |state| state.position)
    }

    /// One reading of a swipe or a hold of the gesture objects `device`,
    /// carrying `pointer`'s modifiers, where the cursor rests.
    fn resting_reading(
        &self,
        contact: NativeContact,
        state: RestingState,
        pointer: NativeDevice,
        action: ReadingAction,
        time: WireTime,
    ) -> NativeReading {
        let reading =
            NativeReading::new(contact, PointerKind::Trackpad, action, time.reading_time())
                .on(state.surface)
                .from_device(state.device)
                .with_primary(true)
                .with_modifiers(self.modifiers_of(pointer));
        self.at(reading, state.at)
    }

    /// A swipe: its steps go on the fingers' travel, while the cursor stays
    /// where the swipe began (the compositor moves no pointer under it).
    fn swipe(
        &mut self,
        device: NativeDevice,
        pointer: NativeDevice,
        event: SwipeWire,
        time: WireTime,
    ) -> Out {
        let mut out = Out::new();
        let (state, phase, (dx, dy)) = match event {
            SwipeWire::Begin { surface, fingers } => {
                // A compositor names at least one finger; a count past a byte
                // is still a swipe of every finger a byte holds.
                let Some(fingers) = NonZeroU8::new(u8::try_from(fingers).unwrap_or(u8::MAX)) else {
                    return out;
                };
                if let Some(index) = self
                    .swipes
                    .iter()
                    .position(|swipe| swipe.resting.device == device)
                {
                    let previous = self.swipes.remove(index);
                    let cancel = self.resting_reading(
                        SWIPE,
                        previous.resting,
                        pointer,
                        ReadingAction::Cancel(NativeCancel::Platform),
                        time,
                    );
                    self.decode(&cancel, &mut out);
                }
                let at = self.gesture_begins(device, pointer);
                let state = SwipeState {
                    resting: RestingState {
                        device,
                        surface,
                        at,
                    },
                    fingers,
                };
                self.swipes.push(state);
                (state, GesturePhase::Began, (0.0, 0.0))
            }
            SwipeWire::Update { dx, dy } => {
                let Some(state) = self
                    .swipes
                    .iter()
                    .find(|swipe| swipe.resting.device == device)
                else {
                    return out;
                };
                (*state, GesturePhase::Changed, (dx, dy))
            }
            SwipeWire::End { cancelled } => {
                let Some(index) = self
                    .swipes
                    .iter()
                    .position(|swipe| swipe.resting.device == device)
                else {
                    return out;
                };
                let phase = if cancelled {
                    GesturePhase::Cancelled
                } else {
                    GesturePhase::Ended
                };
                (self.swipes.remove(index), phase, (0.0, 0.0))
            }
        };
        let reading = self.resting_reading(
            SWIPE,
            state.resting,
            pointer,
            ReadingAction::Swipe(SwipeReading {
                fingers: state.fingers,
                phase,
                dx,
                dy,
            }),
            time,
        );
        self.decode(&reading, &mut out);
        out
    }

    /// A hold: fingers resting where the cursor is, until they lift or start
    /// another gesture.
    fn hold(
        &mut self,
        device: NativeDevice,
        pointer: NativeDevice,
        event: HoldWire,
        time: WireTime,
    ) -> Out {
        let mut out = Out::new();
        let (state, phase) = match event {
            HoldWire::Begin { surface } => {
                if let Some(index) = self.holds.iter().position(|hold| hold.device == device) {
                    let previous = self.holds.remove(index);
                    let cancel = self.resting_reading(
                        HOLD,
                        previous,
                        pointer,
                        ReadingAction::Cancel(NativeCancel::Platform),
                        time,
                    );
                    self.decode(&cancel, &mut out);
                }
                let at = self.gesture_begins(device, pointer);
                let state = RestingState {
                    device,
                    surface,
                    at,
                };
                self.holds.push(state);
                (state, TouchpadHoldPhase::Begin)
            }
            HoldWire::End { cancelled } => {
                let Some(index) = self.holds.iter().position(|hold| hold.device == device) else {
                    return out;
                };
                let phase = if cancelled {
                    TouchpadHoldPhase::Cancelled
                } else {
                    TouchpadHoldPhase::End
                };
                (self.holds.remove(index), phase)
            }
        };
        let reading = self.resting_reading(HOLD, state, pointer, ReadingAction::Hold(phase), time);
        self.decode(&reading, &mut out);
        out
    }

    fn pinch(
        &mut self,
        device: NativeDevice,
        pointer: NativeDevice,
        event: PinchWire,
        time: WireTime,
    ) -> Out {
        let mut out = Out::new();
        let readings: SmallVec<[(GestureComponent, GesturePhase, GestureDelta); 2]> = match event {
            PinchWire::Begin { surface } => {
                if let Some(index) = self.pinches.iter().position(|pinch| pinch.device == device) {
                    let previous = self.pinches.remove(index);
                    let cancel = NativeReading::new(
                        PINCH,
                        PointerKind::Trackpad,
                        ReadingAction::Cancel(NativeCancel::Platform),
                        time.reading_time(),
                    )
                    .on(previous.surface)
                    .from_device(device)
                    .with_primary(true)
                    .with_modifiers(self.modifiers_of(pointer));
                    let cancel = self.at(cancel, previous.focal);
                    self.decode(&cancel, &mut out);
                }
                let focal = self.gesture_begins(device, pointer);
                self.pinches.push(PinchState {
                    device,
                    surface,
                    focal,
                    scale: 1.0,
                });
                smallvec::smallvec![
                    (
                        GestureComponent::Scale,
                        GesturePhase::Began,
                        GestureDelta::None
                    ),
                    (
                        GestureComponent::Rotation,
                        GesturePhase::Began,
                        GestureDelta::None
                    ),
                ]
            }
            PinchWire::Update {
                dx,
                dy,
                scale,
                rotation,
            } => {
                let Some(pinch) = self.pinches.iter_mut().find(|pinch| pinch.device == device)
                else {
                    return out;
                };
                pinch.focal = (pinch.focal.0 + dx, pinch.focal.1 + dy);
                // The scale is since the pinch began; the assembly takes each
                // update's own factor.
                let factor = if scale.is_finite() && scale > 0.0 && pinch.scale > 0.0 {
                    let factor = scale / pinch.scale;
                    pinch.scale = scale;
                    factor
                } else {
                    1.0
                };
                smallvec::smallvec![
                    (
                        GestureComponent::Scale,
                        GesturePhase::Changed,
                        GestureDelta::Scale(factor)
                    ),
                    (
                        GestureComponent::Rotation,
                        GesturePhase::Changed,
                        GestureDelta::Rotation(rotation.to_radians()),
                    ),
                ]
            }
            // Both components end: the gesture is cancelled whole, not left
            // to whichever component the assembly cancels first.
            PinchWire::End { cancelled: true } => smallvec::smallvec![
                (
                    GestureComponent::Scale,
                    GesturePhase::Cancelled,
                    GestureDelta::None
                ),
                (
                    GestureComponent::Rotation,
                    GesturePhase::Cancelled,
                    GestureDelta::None
                ),
            ],
            PinchWire::End { cancelled: false } => smallvec::smallvec![
                (
                    GestureComponent::Scale,
                    GesturePhase::Ended,
                    GestureDelta::None
                ),
                (
                    GestureComponent::Rotation,
                    GesturePhase::Ended,
                    GestureDelta::None
                ),
            ],
        };
        let Some(pinch) = self
            .pinches
            .iter()
            .find(|pinch| pinch.device == device)
            .copied()
        else {
            return out;
        };
        if matches!(event, PinchWire::End { .. }) {
            self.pinches.retain(|held| held.device != device);
        }
        // The readings of one wire event are one report: each but the last is
        // joined to the next, so the window hears one update for them.
        let count = readings.len();
        for (index, (component, phase, delta)) in readings.into_iter().enumerate() {
            let reading = NativeReading::new(
                PINCH,
                PointerKind::Trackpad,
                ReadingAction::Gesture(GestureReading {
                    component,
                    phase,
                    delta,
                    with_next: index + 1 < count,
                }),
                time.reading_time(),
            )
            .on(pinch.surface)
            .from_device(device)
            .with_primary(true)
            .with_modifiers(self.modifiers_of(pointer));
            let reading = self.at(reading, pinch.focal);
            self.decode(&reading, &mut out);
        }
        out
    }
}

/// The item of `items` that `found` picks, made by `make` when none is.
fn entry<T>(items: &mut Vec<T>, found: impl Fn(&T) -> bool, make: impl FnOnce() -> T) -> &mut T {
    let index = items.iter().position(found).unwrap_or_else(|| {
        items.push(make());
        items.len() - 1
    });
    &mut items[index]
}

/// A touch reading.
fn touch_reading(
    device: NativeDevice,
    surface: NativeSurface,
    id: i32,
    action: ReadingAction,
    time: WireTime,
) -> NativeReading {
    NativeReading::new(
        NativeContact(u64::from(id.cast_unsigned())),
        PointerKind::Touch,
        action,
        time.reading_time(),
    )
    .on(surface)
    .from_device(device)
}

/// A scroll step of `values` (horizontal, vertical) in `unit`, in FLUI's
/// direction: a Wayland axis value grows the scroll offset as FLUI's delta
/// does.
fn step(phase: Option<ScrollPhase>, unit: ScrollUnit, values: [f64; 2]) -> Option<ScrollDelta> {
    wheel_step(
        phase,
        unit,
        WheelAmount::offset(values[0]),
        WheelAmount::offset(values[1]),
    )
}

/// The step of fingers or of a wheel without notches, in pixels.
fn precise_step(
    phase: Option<ScrollPhase>,
    values: [f64; 2],
) -> Option<(ScrollDelta, ScrollPrecision)> {
    Some((
        step(phase, ScrollUnit::Pixels, values)?,
        ScrollPrecision::Precise,
    ))
}

/// The step of a wheel frame's `value120` (horizontal, vertical): detents,
/// precise when they are not whole.
pub(crate) fn value120_step(value120: [i32; 2]) -> Option<(ScrollDelta, ScrollPrecision)> {
    let steps = value120.map(DetentSteps::new);
    let precision = if steps.iter().all(|steps| steps.is_whole()) {
        ScrollPrecision::Notched
    } else {
        ScrollPrecision::Precise
    };
    let detents = steps.map(DetentSteps::detents);
    Some((step(None, ScrollUnit::Detents, detents)?, precision))
}

/// A wheel frame's step: detents from `value120` (precise when they are not
/// whole), else from the discrete notches, else the values in pixels.
fn wheel(axes: &AxisFrame) -> Option<(ScrollDelta, ScrollPrecision)> {
    if axes.value120.iter().any(Option::is_some) {
        return value120_step(axes.value120.map(|value| value.unwrap_or(0)));
    }
    let delta = if axes.discrete.iter().any(Option::is_some) {
        let detents = axes.discrete.map(|value| f64::from(value.unwrap_or(0)));
        step(None, ScrollUnit::Detents, detents)
    } else {
        step(None, ScrollUnit::Pixels, axes.values)
    };
    Some((delta?, ScrollPrecision::Notched))
}

#[cfg(test)]
mod tests;
