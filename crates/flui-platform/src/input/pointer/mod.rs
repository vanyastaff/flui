//! FLUI's pointer event vocabulary (ADR-0089 §4, ADR-0143).
//!
//! A backend turns each native mouse, touch, pen and trackpad message into a [`PointerEvent`].
//! The vocabulary is FLUI's own, so no upstream input crate's release reaches a Stable
//! signature, and it carries what the W3C Pointer Events model and the platforms report:
//!
//! - **Identity.** A [`PointerId`] names one contact (a finger, a pen, the mouse) for as long as
//!   it is down or in range; a [`DeviceId`] names the hardware behind it for as long as it is
//!   connected; [`PointerRole`] says whether the contact is its kind's primary one.
//! - **Readings.** A [`PointerSample`] holds the position ([`PointerPosition`], logical pixels,
//!   ADR-0098), the time on the shared monotonic timeline ([`EventTime`]) and the sensors the
//!   device has. A missing sensor is `None`, never a stand-in value. A move also carries the
//!   samples the platform coalesced into it and the ones it predicts.
//! - **Sequences.** A contact is `Down`, any number of `Move`s and `ButtonChange`s, then `Up`
//!   or `Cancel`. A sequence never just stops: losing the window's capture, the device or the
//!   gesture to the system ends it with a [`PointerCancel`] that says why.
//! - **Scrolling and trackpad gestures.** [`ScrollEvent`] keeps the delta's unit, its
//!   precision and its gesture phase, and a two-finger trackpad pan is a phased scroll on
//!   every backend; [`PanZoomEvent`] carries a trackpad's pinch and rotation as one cumulative
//!   transform about a focal point between `Start` and `End`; [`SmartZoomEvent`] is the
//!   trackpad's two-finger double-tap; [`TouchpadHoldEvent`] is fingers resting on a touchpad,
//!   which stops whatever coasts; [`TouchpadSwipeEvent`] is a swipe of three fingers or more,
//!   a gesture of its own with a cumulative travel, never a scroll.
//! - **A locked pointer.** While a window holds the pointer in place
//!   ([`CursorGrab::Locked`](crate::CursorGrab::Locked)) its motion is a [`RawMotion`]: a
//!   [`MotionDelta`], before or after the system's acceleration, instead of moves.
//!
//! Every number is a validated newtype ([`PointerPosition`], [`Pressure`], [`PenOrientation`],
//! [`ScrollDelta`], [`PanZoomTransform`], …) whose fallible constructor states its NaN,
//! infinity and range policy and returns an [`InputValueError`], so no NaN or infinity reaches
//! hit-testing, velocity tracking or layout.
//!
//! # Examples
//!
//! A backend building a mouse press:
//!
//! ```
//! use flui_foundation::geometry::Point;
//! use flui_platform::EventTime;
//! use flui_platform::input::keyboard::Modifiers;
//! use flui_platform::input::pointer::{
//!     PointerButton, PointerButtons, PointerEvent, PointerId, PointerSource, PointerKind,
//!     PointerPosition, PointerPress, PointerRole, PointerSample,
//! };
//!
//! let mouse = PointerSource::new(PointerId::try_from(1_u64)?, PointerKind::Mouse)
//!     .with_role(PointerRole::Primary);
//! let at = PointerSample::new(
//!     EventTime::from_nanos(1_000),
//!     PointerPosition::try_new(Point::new(12.0, 30.5))?,
//! );
//! let press = PointerEvent::Down(
//!     PointerPress::new(mouse, PointerButton::PRIMARY, PointerButtons::NONE, at)
//!         .with_modifiers(Modifiers::SHIFT),
//! );
//! let PointerEvent::Down(down) = &press else { unreachable!() };
//! assert!(down.buttons().contains(PointerButton::PRIMARY));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod buttons;
mod pan_zoom;
mod raw_motion;
mod sample;
mod scroll;
mod touchpad;
mod value;

use core::marker::PhantomData;
use core::num::{NonZeroU8, NonZeroU64, TryFromIntError};
use flui_foundation::ShortSort as _;

pub use buttons::{InvalidButtonNumber, PointerButton, PointerButtons};
pub use pan_zoom::{PanZoomEvent, PanZoomPhase, PanZoomTransform, SmartZoomEvent};
pub use raw_motion::{MotionAcceleration, MotionDelta, RawMotion};
pub use sample::PointerSample;
pub use scroll::{
    ScrollDelta, ScrollEvent, ScrollInversion, ScrollPhase, ScrollPrecision, ScrollUnit,
};
pub use touchpad::{
    SwipeOffset, TouchpadHoldEvent, TouchpadHoldPhase, TouchpadSwipeEvent, TouchpadSwipePhase,
};
pub use value::{
    ContactSize, HoverDistance, InputValueError, PenOrientation, PointerPosition, Pressure,
    Quantity, TangentialPressure, Twist,
};

pub use flui_foundation::PressId;

use crate::EventTime;
use crate::input::keyboard::Modifiers;

/// One contact: a finger, a pen, the mouse, a trackpad gesture.
///
/// Unique among the window's active pointers while the contact is down or in range. A backend
/// may reuse an id once its sequence has ended with `Up`, `Cancel` or `Leave`, so a consumer
/// that keeps per-pointer state drops it at the end of the sequence. The id says nothing about
/// the contact's kind or whether it is primary: [`PointerSource`] carries both.
///
/// # Examples
///
/// ```
/// use flui_platform::input::pointer::PointerId;
///
/// let finger = PointerId::try_from(7_u64)?;
/// assert_eq!(finger.get().get(), 7);
/// assert!(PointerId::try_from(0_u64).is_err());
/// # Ok::<(), core::num::TryFromIntError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PointerId(NonZeroU64);

impl PointerId {
    /// The id `value`.
    #[must_use]
    pub const fn new(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// The id's value.
    #[must_use]
    pub const fn get(self) -> NonZeroU64 {
        self.0
    }
}

impl From<NonZeroU64> for PointerId {
    fn from(value: NonZeroU64) -> Self {
        Self(value)
    }
}

impl From<PointerId> for NonZeroU64 {
    fn from(id: PointerId) -> Self {
        id.0
    }
}

impl TryFrom<u64> for PointerId {
    type Error = TryFromIntError;

    /// The id `value`.
    ///
    /// # Errors
    ///
    /// [`TryFromIntError`] for zero.
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        NonZeroU64::try_from(value).map(Self)
    }
}

/// The hardware behind a pointer: one mouse, one pen, one touch screen.
///
/// Stable for as long as the device stays connected, so two mice or two pens can be told
/// apart. Whether the same physical device keeps its id across a reconnection is up to the
/// platform.
///
/// # Examples
///
/// ```
/// use flui_platform::input::pointer::DeviceId;
///
/// let pen = DeviceId::try_from(0x2a_u64)?;
/// assert_eq!(pen.get().get(), 0x2a);
/// # Ok::<(), core::num::TryFromIntError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(NonZeroU64);

impl DeviceId {
    /// The keyboard, as the device of a keyboard-driven input sequence. Reserved: a
    /// backend never assigns it to hardware.
    pub const KEYBOARD: Self = Self::reserved(2);

    /// Assistive technology, as the device of an action it requests (ADR-0207 §4).
    /// Reserved: a backend never assigns it to hardware.
    pub const ASSISTIVE: Self = Self::reserved(1);

    /// The application itself, as the device of a programmatic or auto-scroll sequence
    /// (ADR-0207 §4). Reserved: a backend never assigns it to hardware.
    pub const PROGRAMMATIC: Self = Self::reserved(0);

    /// The driver agent, as the device of the input it plays into a window (ADR-0288).
    /// Reserved: a backend never assigns it to hardware. Unlike the contactless devices
    /// [`is_reserved`](Self::is_reserved) names, its pointers touch down, move and lift
    /// like a mouse, pen or finger.
    pub const AGENT: Self = Self::reserved(3);

    const fn reserved(below_max: u64) -> Self {
        match NonZeroU64::new(u64::MAX - below_max) {
            Some(value) => Self(value),
            None => panic!("BUG: a reserved device id is near u64::MAX"),
        }
    }

    /// Whether this is one of the reserved contactless devices, which no backend
    /// assigns to hardware.
    #[must_use]
    pub const fn is_reserved(self) -> bool {
        self.0.get() >= Self::KEYBOARD.0.get()
    }

    /// The id `value`.
    #[must_use]
    pub const fn new(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// The id's value.
    #[must_use]
    pub const fn get(self) -> NonZeroU64 {
        self.0
    }
}

impl From<NonZeroU64> for DeviceId {
    fn from(value: NonZeroU64) -> Self {
        Self(value)
    }
}

impl From<DeviceId> for NonZeroU64 {
    fn from(id: DeviceId) -> Self {
        id.0
    }
}

impl TryFrom<u64> for DeviceId {
    type Error = TryFromIntError;

    /// The id `value`.
    ///
    /// # Errors
    ///
    /// [`TryFromIntError`] for zero.
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        NonZeroU64::try_from(value).map(Self)
    }
}

/// Which end of a pen is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum PenTool {
    /// The writing tip.
    #[default]
    Tip,
    /// The eraser end. It can come into range, hover and touch exactly like the tip, and the
    /// user can flip the pen mid-hover, so it is the pen's tool, not a button.
    Eraser,
}

/// The kind of device behind a pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum PointerKind {
    /// A mouse or other indirect cursor device.
    Mouse,
    /// A finger on a touch screen.
    Touch,
    /// A pen or stylus, with the end in use.
    Pen {
        /// The tip or the eraser.
        tool: PenTool,
    },
    /// A trackpad gesture ([`PanZoomEvent`]). A trackpad that moves the cursor reports as
    /// [`Mouse`](Self::Mouse).
    Trackpad,
    /// A pointer with no physical contact: a gamepad-driven cursor, a dwell or switch device
    /// driving a pointer of its own, UI automation, a future XR ray. Which one is the event's
    /// [`DeviceId`] ([`PointerSource::device`]), so the kind carries no fields of its own: routing
    /// treats every contactless pointer alike (ADR-0216 §3).
    Virtual,
    /// The platform did not say.
    Unknown,
}

/// Whether a contact is its kind's primary one: the W3C `isPrimary`.
///
/// The mouse, the first finger down while no other finger touches and the first pen in range
/// are primary. A consumer that follows only one contact follows the primary one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the W3C `isPrimary`: a contact is its kind's primary one or not"
)]
pub enum PointerRole {
    /// The primary contact of its kind.
    Primary,
    /// Any further contact.
    #[default]
    Additional,
}

/// Who an event comes from: the contact, its device and its kind.
///
/// Built with [`PointerSource::new`], [`with_device`](Self::with_device) and
/// [`with_role`](Self::with_role).
///
/// # Examples
///
/// ```
/// use flui_platform::input::pointer::{DeviceId, PenTool, PointerId, PointerSource, PointerKind, PointerRole};
///
/// let pen = PointerSource::new(PointerId::try_from(3_u64)?, PointerKind::Pen { tool: PenTool::Eraser })
///     .with_device(DeviceId::try_from(9_u64)?)
///     .with_role(PointerRole::Primary);
/// assert!(pen.is_primary());
/// # Ok::<(), core::num::TryFromIntError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PointerSource {
    /// The contact.
    pub id: PointerId,
    /// The hardware behind it, when the platform reports it.
    pub device: Option<DeviceId>,
    /// The kind of device.
    pub kind: PointerKind,
    /// Whether this is its kind's primary contact.
    pub role: PointerRole,
}

impl PointerSource {
    /// An [additional](PointerRole::Additional) contact `id` of `kind`, with no device id.
    #[must_use]
    pub const fn new(id: PointerId, kind: PointerKind) -> Self {
        Self {
            id,
            device: None,
            kind,
            role: PointerRole::Additional,
        }
    }

    /// This contact, reported by `device`.
    #[must_use]
    pub const fn with_device(self, device: DeviceId) -> Self {
        Self {
            device: Some(device),
            ..self
        }
    }

    /// This contact in `role`.
    #[must_use]
    pub const fn with_role(self, role: PointerRole) -> Self {
        Self { role, ..self }
    }

    /// Whether this is its kind's primary contact.
    #[must_use]
    pub const fn is_primary(&self) -> bool {
        matches!(self.role, PointerRole::Primary)
    }
}

mod sealed {
    pub trait Sealed {}
}

/// The direction of a [`PointerButtonEvent`], fixed in its type: [`Press`] or [`Release`].
///
/// Sealed: the two directions are the only ones, so a `Down` can only ever carry a press and
/// an `Up` a release.
pub trait ButtonDirection: sealed::Sealed + Copy + core::fmt::Debug + PartialEq {
    /// Whether the event's button went down.
    const PRESSED: bool;
}

/// A button went down: the direction of [`PointerPress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Press;

/// A button came up: the direction of [`PointerRelease`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Release;

impl sealed::Sealed for Press {}
impl sealed::Sealed for Release {}

impl ButtonDirection for Press {
    const PRESSED: bool = true;
}

impl ButtonDirection for Release {
    const PRESSED: bool = false;
}

/// A button went down.
pub type PointerPress = PointerButtonEvent<Press>;

/// A button came up.
pub type PointerRelease = PointerButtonEvent<Release>;

/// A button went down or up on a pointer, the direction `D` fixed by the type (typestate).
///
/// `buttons` is the set held **after** the change: on a press it contains `button`, on a
/// release it does not. [`PointerButtonEvent::new`] makes that true whatever the platform
/// reported. [`PointerEvent::Down`] takes only a [`PointerPress`] and [`PointerEvent::Up`]
/// only a [`PointerRelease`], so a release cannot start a sequence.
///
/// # Examples
///
/// `tests/compile_fail/a_release_cannot_start_a_pointer_sequence.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// Changing only the constructor to a press makes the same sequence compile:
///
/// ```
/// # use flui_foundation::geometry::Point;
/// # use flui_platform::EventTime;
/// # use flui_platform::input::pointer::*;
/// # let info = PointerSource::new(PointerId::try_from(1_u64).unwrap(), PointerKind::Mouse);
/// # let at = PointerSample::new(EventTime::from_nanos(0), PointerPosition::try_new(Point::new(0.0, 0.0)).unwrap());
/// let button = PointerPress::new(info, PointerButton::PRIMARY, PointerButtons::NONE, at);
/// let _ = PointerEvent::Down(button);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PointerButtonEvent<D: ButtonDirection> {
    /// Who pressed or released.
    pub pointer: PointerSource,
    button: PointerButton,
    buttons: PointerButtons,
    /// The modifiers held.
    pub modifiers: Modifiers,
    /// The platform's click count for a press (2 for a double-click), or `None` when the
    /// platform does not count clicks and the framework's recognizers decide.
    pub click_count: Option<NonZeroU8>,
    /// Where and when it happened.
    pub sample: PointerSample,
    press: Option<PressId>,
    /// The press landed while its window was not the active one
    /// ([`PointerPress::is_first_click`](PointerButtonEvent::is_first_click)); always
    /// `false` on a release.
    first_click: bool,
    direction: PhantomData<D>,
}

impl<D: ButtonDirection> PointerButtonEvent<D> {
    /// The button that changed.
    #[must_use]
    pub fn button(&self) -> PointerButton {
        self.button
    }

    /// The press sequence this change belongs to, as the host that decoded it
    /// minted it: the same id on the press that began the sequence, on every
    /// further button change in it and on the release that ends it. `None`
    /// for an event no host decoded (a synthesized or replayed one), which
    /// nothing native can start from.
    #[must_use]
    pub const fn press(&self) -> Option<PressId> {
        self.press
    }

    /// The buttons held after the change; [`new`](Self::new) keeps it consistent with
    /// [`button`](Self::button), and the fields cannot be changed apart.
    #[must_use]
    pub fn buttons(&self) -> PointerButtons {
        self.buttons
    }

    /// `button` changing in direction `D` on top of the platform's `buttons`. The stored set
    /// holds `button` after a press and not after a release.
    #[must_use]
    pub const fn new(
        pointer: PointerSource,
        button: PointerButton,
        buttons: PointerButtons,
        sample: PointerSample,
    ) -> Self {
        let buttons = if D::PRESSED {
            buttons.with(button)
        } else {
            buttons.without(button)
        };
        Self {
            pointer,
            button,
            buttons,
            modifiers: Modifiers::NONE,
            click_count: None,
            sample,
            press: None,
            first_click: false,
            direction: PhantomData,
        }
    }

    /// This event in the press sequence `press`, which the host minted when
    /// the sequence began.
    #[must_use]
    pub const fn with_press(self, press: PressId) -> Self {
        Self {
            press: Some(press),
            ..self
        }
    }

    /// This event with `modifiers` held.
    #[must_use]
    pub const fn with_modifiers(self, modifiers: Modifiers) -> Self {
        Self { modifiers, ..self }
    }

    /// This event with the platform's click count.
    #[must_use]
    pub const fn with_click_count(self, click_count: NonZeroU8) -> Self {
        Self {
            click_count: Some(click_count),
            ..self
        }
    }

    /// Whether this is a press that brought its window forward: it landed while the window
    /// was not the active one, and the host delivered it because it lies in an
    /// [`InputRegionKind::FirstClick`](crate::input::regions::InputRegionKind::FirstClick)
    /// region. The framework hands such a press to the widgets only when its hit path runs
    /// through the box that reported the region. Only the macOS host marks presses; on
    /// Windows, X11 and Wayland FLUI delivers the activating click unmarked. Always `false`
    /// on a release.
    #[must_use]
    pub const fn is_first_click(&self) -> bool {
        self.first_click
    }
}

impl PointerButtonEvent<Press> {
    /// This press as the click that brought its window forward
    /// ([`is_first_click`](Self::is_first_click)).
    #[must_use]
    pub const fn with_first_click(self) -> Self {
        Self {
            first_click: true,
            ..self
        }
    }
}

/// A further button changed while a contact continues: [`PointerEvent::ButtonChange`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a further button goes down or comes up"
)]
pub enum ButtonChange {
    /// Another button went down.
    Pressed(PointerPress),
    /// A button came up while another is still held.
    Released(PointerRelease),
}

/// A pointer moved, with the readings the platform coalesced into this event and the ones it
/// predicts.
///
/// `coalesced` holds the readings between the previous move and `current`, oldest first,
/// without `current` itself; `predicted` holds readings expected after `current`, oldest
/// first. A consumer that only needs the latest position reads `current`; velocity tracking
/// and ink read every coalesced reading.
/// Position mapping preserves these admitted observations even when distinct
/// source positions round to equal local values; it does not filter them again.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PointerMove {
    /// Who moved.
    pub pointer: PointerSource,
    /// The buttons held.
    pub buttons: PointerButtons,
    /// The modifiers held.
    pub modifiers: Modifiers,
    current: PointerSample,
    coalesced: Vec<PointerSample>,
    predicted: Vec<PointerSample>,
    in_frame: FramePlace,
}

/// Where a movement puts its contact for the frame it is delivered in.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FramePlace {
    /// At the current reading.
    AsMeasured,
    /// Where a host that follows the contact puts it.
    At(PointerPosition),
    /// There as well, in a frame whose readings were delivered before.
    Repeated(PointerPosition),
}

/// Drops the oldest of `samples` beyond the latest `limit`.
fn keep_latest(samples: &mut Vec<PointerSample>, limit: usize) {
    drop(samples.drain(..samples.len().saturating_sub(limit)));
}

/// Two movements describe different contact metadata and cannot be coalesced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("pointer metadata differs between movements")]
pub struct MismatchedPointerSource;

impl PointerMove {
    /// The measured history that folding moves into one keeps
    /// ([`try_coalesce_from`](Self::try_coalesce_from)): the latest readings,
    /// enough for a velocity estimate, however long a frame stalls.
    pub const COALESCED_HISTORY_LIMIT: usize = 100;

    /// Convert positions without changing the admitted readings.
    ///
    /// The returned movement preserves pointer metadata, buttons, modifiers,
    /// timestamps, sensors, and the order and number of measured and predicted
    /// readings. Distinct source readings remain distinct even when their mapped
    /// positions coincide. Coordinate conversion does not repeat history admission.
    /// The source movement is unchanged.
    ///
    /// # Errors
    /// Returns the mapper's first error without publishing a partial movement.
    pub fn try_map_positions<E>(
        &self,
        map: impl FnMut(PointerPosition) -> Result<PointerPosition, E>,
    ) -> Result<Self, E> {
        let mut mapped = Self::new(self.pointer, self.buttons, self.current);
        self.try_map_positions_into(&mut mapped, map)?;
        Ok(mapped)
    }

    /// [`try_map_positions`](Self::try_map_positions) into a movement kept
    /// from an earlier conversion, whose history buffers it reuses: a
    /// conversion that needs no more room than they have allocates nothing.
    ///
    /// # Errors
    /// Returns the mapper's first error; `into` then holds part of the
    /// conversion and is only fit for another.
    pub fn try_map_positions_into<E>(
        &self,
        into: &mut Self,
        mut map: impl FnMut(PointerPosition) -> Result<PointerPosition, E>,
    ) -> Result<(), E> {
        into.coalesced.clear();
        into.predicted.clear();
        into.in_frame = match self.in_frame {
            FramePlace::AsMeasured => FramePlace::AsMeasured,
            FramePlace::At(position) => FramePlace::At(map(position)?),
            FramePlace::Repeated(position) => FramePlace::Repeated(map(position)?),
        };
        let mut mapped = |sample: &PointerSample| {
            let mut sample = *sample;
            sample.position = map(sample.position)?;
            Ok(sample)
        };
        into.pointer = self.pointer;
        into.buttons = self.buttons;
        into.modifiers = self.modifiers;
        into.current = mapped(&self.current)?;
        for (from, to) in [
            (&self.coalesced, &mut into.coalesced),
            (&self.predicted, &mut into.predicted),
        ] {
            to.reserve_exact(from.len());
            for sample in from {
                to.push(mapped(sample)?);
            }
        }
        Ok(())
    }

    /// Fold an earlier movement that is not delivered into this one.
    ///
    /// This movement keeps its current reading, predictions, buttons and
    /// modifiers. Its history becomes the latest
    /// [`COALESCED_HISTORY_LIMIT`](Self::COALESCED_HISTORY_LIMIT) of `older`'s
    /// history, `older`'s current reading and its own history, in the order
    /// [`with_coalesced`](Self::with_coalesced) gives: oldest first, without a
    /// reading later than the current one or an exact copy of it. Repeated
    /// historical readings remain distinct: a coarse timestamp does not
    /// identify a reading.
    ///
    /// `older`'s history is taken with its storage, so a movement that every
    /// next one folds in is not copied; the rest of `older` is unchanged.
    ///
    /// # Errors
    /// [`MismatchedPointerSource`] when the two are not of one complete
    /// [`PointerSource`]; both are then unchanged.
    pub fn try_coalesce_from(&mut self, older: &mut Self) -> Result<(), MismatchedPointerSource> {
        if self.pointer != older.pointer {
            return Err(MismatchedPointerSource);
        }
        let retired = older.current;
        let mut samples = std::mem::take(&mut older.coalesced);
        // Checked histories end at their own current reading. These boundaries
        // prove the concatenation is ordered and excludes this current reading.
        let ordered = retired.time < self.current.time
            && self
                .coalesced
                .first()
                .is_none_or(|sample| sample.time >= retired.time);
        samples.push(retired);
        samples.extend_from_slice(&self.coalesced);
        if !ordered {
            samples.retain(|sample| sample.time <= self.current.time && *sample != self.current);
            samples.sort_short_by_key(|sample| sample.time);
        }
        keep_latest(&mut samples, Self::COALESCED_HISTORY_LIMIT);
        self.coalesced = samples;
        Ok(())
    }

    /// The latest reading.
    #[must_use]
    pub const fn current(&self) -> &PointerSample {
        &self.current
    }

    /// Earlier readings folded into this event, oldest first and not later than
    /// [`current`](Self::current). Read-only, so the ordering cannot be broken after
    /// [`with_coalesced`](Self::with_coalesced) established it.
    #[must_use]
    pub fn coalesced(&self) -> &[PointerSample] {
        &self.coalesced
    }

    /// Readings the platform predicts after [`current`](Self::current), oldest first.
    #[must_use]
    pub fn predicted(&self) -> &[PointerSample] {
        &self.predicted
    }

    /// Where the contact is for the frame this movement is delivered in.
    ///
    /// A host that follows a finger at frame time puts the position here
    /// ([`set_frame_position`](Self::set_frame_position)); otherwise it is the
    /// position of [`current`](Self::current). What is drawn under the finger
    /// follows this one. A decision about the gesture (a slop, a speed) reads
    /// the measured readings.
    #[must_use]
    pub const fn frame_position(&self) -> PointerPosition {
        match self.in_frame {
            FramePlace::At(position) | FramePlace::Repeated(position) => position,
            FramePlace::AsMeasured => self.current.position,
        }
    }

    /// Say where the contact is for the frame this movement is delivered in.
    pub const fn set_frame_position(&mut self, position: PointerPosition) {
        self.in_frame = match self.in_frame {
            FramePlace::Repeated(_) => FramePlace::Repeated(position),
            FramePlace::AsMeasured | FramePlace::At(_) => FramePlace::At(position),
        };
    }

    /// This movement for a later frame, in which the contact is at `position`
    /// though nothing new was measured: the same current reading, no history
    /// and no predictions.
    #[must_use]
    pub const fn repeated_at(&self, position: PointerPosition) -> Self {
        Self {
            pointer: self.pointer,
            buttons: self.buttons,
            modifiers: self.modifiers,
            current: self.current,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            in_frame: FramePlace::Repeated(position),
        }
    }

    /// Whether the readings of this movement were delivered before
    /// ([`repeated_at`](Self::repeated_at)), so that only
    /// [`frame_position`](Self::frame_position) is new.
    #[must_use]
    pub const fn is_repeat(&self) -> bool {
        matches!(self.in_frame, FramePlace::Repeated(_))
    }

    /// A move to `current` with no coalesced or predicted readings and no modifiers.
    #[must_use]
    pub const fn new(
        pointer: PointerSource,
        buttons: PointerButtons,
        current: PointerSample,
    ) -> Self {
        Self {
            pointer,
            buttons,
            modifiers: Modifiers::NONE,
            current,
            coalesced: Vec::new(),
            predicted: Vec::new(),
            in_frame: FramePlace::AsMeasured,
        }
    }

    /// This move with `modifiers` held.
    #[must_use]
    pub fn with_modifiers(self, modifiers: Modifiers) -> Self {
        Self { modifiers, ..self }
    }

    /// This move with the coalesced readings `samples`: sorted oldest first, keeping only
    /// those not later than `current` and dropping an exact copy of `current` (a reading
    /// that merely shares its time is kept).
    #[must_use]
    pub fn with_coalesced(self, mut samples: Vec<PointerSample>) -> Self {
        let current = self.current;
        samples.retain(|sample| sample.time <= current.time && *sample != current);
        samples.sort_short_by_key(|sample| sample.time);
        Self {
            coalesced: samples,
            ..self
        }
    }

    /// This move with the predicted readings `samples`: sorted oldest first, keeping only
    /// those not earlier than `current` and dropping an exact copy of `current`.
    #[must_use]
    pub fn with_predicted(self, mut samples: Vec<PointerSample>) -> Self {
        let current = self.current;
        samples.retain(|sample| sample.time >= current.time && *sample != current);
        samples.sort_short_by_key(|sample| sample.time);
        Self {
            predicted: samples,
            ..self
        }
    }
}

/// An event that only says a pointer did something at a moment: entering or leaving the
/// window.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PointerSignal {
    /// Who.
    pub pointer: PointerSource,
    /// When the platform observed it.
    pub time: EventTime,
    /// Where the pointer was, when the platform says.
    pub position: Option<PointerPosition>,
}

impl PointerSignal {
    /// A signal from `pointer` at `time` with no position.
    #[must_use]
    pub const fn new(pointer: PointerSource, time: EventTime) -> Self {
        Self {
            pointer,
            time,
            position: None,
        }
    }

    /// This signal at `position`.
    #[must_use]
    pub const fn with_position(self, position: PointerPosition) -> Self {
        Self {
            position: Some(position),
            ..self
        }
    }
}

/// Why a pointer's sequence ended without its `Up`.
///
/// Whatever the reason, the consumer ends the sequence the same way: no tap, no fling, no
/// drop. The reason is for diagnostics and for policy that differs by cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CancelReason {
    /// The platform cancelled the contact: a system gesture took it over, palm rejection
    /// discarded it, a touch-cancel arrived.
    Platform,
    /// The window lost the pointer capture it held for the sequence, so the release will not
    /// be delivered to it.
    CaptureLost,
    /// The window lost focus or was deactivated mid-sequence.
    FocusLost,
    /// The device was disconnected.
    DeviceRemoved,
    /// The release could not be used, so where the sequence ended is unknown: the platform's
    /// position was not finite, or a target drawn in perspective has no point there.
    InvalidInput,
    /// The gesture arena gave the continuing contact to a recognizer another route target
    /// feeds (ADR-0208 rule 5), as a browser's `pointercancel` does when it takes over. Only
    /// the framework emits it; a backend never does.
    Claimed,
    /// A newer contact took the pointer's place: a Down arrived for a pointer whose earlier
    /// contact never ended, or the binding's contact limit was reached and this was its
    /// oldest contact. Only the framework emits it; a backend never does.
    Superseded,
}

/// A pointer's sequence ended without its `Up`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PointerCancel {
    /// Whose sequence ended.
    pub pointer: PointerSource,
    /// When the platform observed the cancellation.
    pub time: EventTime,
    /// Why it ended.
    pub reason: CancelReason,
}

impl PointerCancel {
    /// `pointer`'s sequence cancelled at `time` for `reason`.
    #[must_use]
    pub const fn new(pointer: PointerSource, time: EventTime, reason: CancelReason) -> Self {
        Self {
            pointer,
            time,
            reason,
        }
    }
}

/// A pointer device was connected or disconnected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PointerDeviceChange {
    /// The device.
    pub device: DeviceId,
    /// What kind of device it is.
    pub kind: PointerKind,
    /// When the platform observed the change.
    pub time: EventTime,
}

impl PointerDeviceChange {
    /// `device` of `kind` changing at `time`.
    #[must_use]
    pub const fn new(device: DeviceId, kind: PointerKind, time: EventTime) -> Self {
        Self { device, kind, time }
    }
}

/// One pointer input event, as a backend delivers it to a window.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PointerEvent {
    /// A contact began: the first button went down, a finger or a pen tip touched.
    Down(PointerPress),
    /// Another button went down or came up while the contact continues (a right-click during
    /// a left drag). The sequence stays the same one.
    ButtonChange(ButtonChange),
    /// The contact ended: the last button came up, the finger or pen lifted.
    Up(PointerRelease),
    /// The pointer moved, in contact or hovering.
    Move(PointerMove),
    /// The pointer's sequence ended without an `Up`.
    Cancel(PointerCancel),
    /// The pointer entered the window, or a pen came into range over it.
    Enter(PointerSignal),
    /// The pointer left the window, or a pen went out of range. A contact still down is
    /// cancelled first, not left behind.
    Leave(PointerSignal),
    /// A wheel or trackpad scroll.
    Scroll(ScrollEvent),
    /// Fingers came to rest on a touchpad, lifted, or started a gesture. Its `Begin` stops a
    /// framework fling in progress, as the platform's own momentum stops.
    TouchpadHold(TouchpadHoldEvent),
    /// A trackpad pinch/rotate gesture event. A two-finger pan is a phased
    /// [`Scroll`](Self::Scroll), never this.
    PanZoom(PanZoomEvent),
    /// A swipe of three fingers or more across a touchpad: a gesture, never a
    /// [`Scroll`](Self::Scroll).
    TouchpadSwipe(TouchpadSwipeEvent),
    /// The platform's smart zoom: a two-finger double-tap on a trackpad. One discrete
    /// event, offered to the innermost target that claims it.
    SmartZoom(SmartZoomEvent),
    /// A locked pointer's device moved
    /// ([`CursorGrab::Locked`](crate::CursorGrab::Locked)): it arrives
    /// instead of [`Move`](Self::Move) while the window holds the pointer in
    /// place, and never otherwise.
    RawMotion(RawMotion),
    /// A pointer device was connected.
    DeviceAdded(PointerDeviceChange),
    /// A pointer device was disconnected. A backend cancels each of its active contacts with
    /// [`CancelReason::DeviceRemoved`] first; a consumer that still holds a sequence for the
    /// device ends it here.
    DeviceRemoved(PointerDeviceChange),
}
