//! The phase grammar every backend's scrolling shares (ADR-0217 §4).
//!
//! A two-finger trackpad pan is a scroll with [`ScrollPhase`]s on every OS,
//! and platform momentum is `ScrollPhase::Momentum*`, whatever the native
//! event family (AppKit `scrollWheel:` phases, the Wayland finger axis source and
//! Direct Manipulation's contact phases). Backends report the native phases as plain
//! [`ScrollReading`]s; [`ScrollPhases`] turns them into the owned phase.

use flui_foundation::geometry::Point;
use flui_platform::EventTime;
use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{
    PointerEvent, PointerPosition, ScrollDelta, ScrollEvent, ScrollInversion, ScrollPhase,
    ScrollPrecision,
};

use super::{ContactRegistry, GesturePhase, NativeContact, NativeDevice, NativeSurface, RawPoint};
use crate::input::primary_mouse_info;
use flui_platform::PlatformInput;

/// A scroll event's native phases, as plain data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollReading {
    /// The fingers' gesture phase, when the event is part of one.
    pub fingers: Option<GesturePhase>,
    /// The platform's momentum phase, when the event is momentum.
    pub momentum: Option<GesturePhase>,
    /// Whether the delta is precise (pixels) rather than notched.
    pub precise: bool,
}

impl ScrollReading {
    /// A reading in the fingers' `phase`.
    #[must_use]
    pub const fn fingers(phase: GesturePhase, precise: bool) -> Self {
        Self {
            fingers: Some(phase),
            momentum: None,
            precise,
        }
    }

    /// A momentum reading in `phase`.
    #[must_use]
    pub const fn momentum(phase: GesturePhase) -> Self {
        Self {
            fingers: None,
            momentum: Some(phase),
            precise: true,
        }
    }
}

/// The finger scroll gestures open per surface and device.
#[derive(Debug, Clone, Default)]
pub struct ScrollPhases {
    open: Vec<(NativeSurface, Option<NativeDevice>)>,
}

impl ScrollPhases {
    /// The owned phase of `reading` from `device` on `surface`, committing
    /// whether its finger gesture is open.
    ///
    /// Momentum wins over a finger phase reported with it. A `Changed`
    /// outside an open gesture is a phased step only when precise: a notched
    /// wheel that reports "moved" with no begin is a wheel tick, with no
    /// phase. A `Cancelled` outside an open gesture has no phase either.
    pub fn phase(
        &mut self,
        surface: NativeSurface,
        device: Option<NativeDevice>,
        reading: ScrollReading,
    ) -> Option<ScrollPhase> {
        if let Some(momentum) = reading.momentum {
            return Some(match momentum {
                GesturePhase::Began => ScrollPhase::MomentumBegan,
                GesturePhase::Changed => ScrollPhase::MomentumChanged,
                GesturePhase::Ended | GesturePhase::Cancelled => ScrollPhase::MomentumEnded,
            });
        }
        let key = (surface, device);
        let open = self.open.iter().position(|entry| *entry == key);
        match reading.fingers? {
            GesturePhase::Began => {
                if open.is_none() {
                    self.open.push(key);
                }
                Some(ScrollPhase::Began)
            }
            GesturePhase::Changed => {
                (open.is_some() || reading.precise).then_some(ScrollPhase::Changed)
            }
            GesturePhase::Ended => {
                if let Some(index) = open {
                    self.open.swap_remove(index);
                }
                Some(ScrollPhase::Ended)
            }
            // A cancel of a gesture that never began (AppKit cancels a
            // finger that only rested) has nothing to take back.
            GesturePhase::Cancelled => open.map(|index| {
                self.open.swap_remove(index);
                ScrollPhase::Cancelled
            }),
        }
    }

    /// Forget the gestures open on `surface` (the window closed or lost its
    /// input).
    pub fn cancel_surface(&mut self, surface: NativeSurface) {
        self.open.retain(|(open, _)| *open != surface);
    }

    /// Forget the gestures of a removed `device`.
    pub fn remove_device(&mut self, device: NativeDevice) {
        self.open.retain(|(_, open)| *open != Some(device));
    }
}

/// One scroll step of a contact, as plain data: a wheel turn or a trackpad
/// pan, its phase already resolved by [`ScrollPhases`] for a phased one.
///
/// [`ContactRegistry::scroll`](super::ContactRegistry::scroll) turns it into
/// the scroll, so a native recording holds the step as one row and replays
/// it on any host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactScroll {
    /// The surface.
    pub surface: NativeSurface,
    /// The device, when the platform names one.
    pub device: Option<NativeDevice>,
    /// The contact that scrolls: the cursor of a mouse or a trackpad.
    pub contact: NativeContact,
    /// Where the event says the cursor is, in logical pixels of the surface;
    /// `None` when it says nothing and the contact's last position applies.
    pub position: Option<RawPoint>,
    /// The owned phase; `None` for an unphased wheel step.
    pub phase: Option<ScrollPhase>,
    /// How far, in the owned sign (positive scrolls down and right).
    pub delta: ScrollDelta,
    /// Whether the delta is precise.
    pub precision: ScrollPrecision,
    /// Whether the platform reversed the device's direction.
    pub inversion: ScrollInversion,
    /// When, already on the event timeline.
    pub time: EventTime,
    /// The modifiers held.
    pub modifiers: Modifiers,
}

impl ContactRegistry {
    /// The scroll `reading` delivers at its position, or at its contact's last
    /// one when it carries none or one that is not finite. `None` when there
    /// is neither.
    ///
    /// A cursor can scroll before its first move opens its contact: a step
    /// that says where it is is then the primary mouse's.
    ///
    /// A step inside a gesture is the cursor's, whichever device moved the
    /// cursor last, unless the reading names one: a mouse moved during a
    /// touchpad's pan or its momentum starts no other gesture.
    #[must_use]
    pub fn scroll(&self, reading: &ContactScroll) -> Option<PlatformInput> {
        // A place no recording can hold says nothing, live or replayed.
        let position = reading
            .position
            .filter(|at| at.x.is_finite() && at.y.is_finite());
        let reading = &ContactScroll {
            position,
            ..*reading
        };
        journal!(self.journal, super::capture::CapturedCall::Scroll(reading));
        self.scroll_derived(reading)
    }

    /// [`scroll`](Self::scroll) for a step that a call the registry already
    /// reported derives, such as a touchpad viewport's pan: replaying that call
    /// derives it again, so it is not reported on its own.
    pub(crate) fn scroll_derived(&self, reading: &ContactScroll) -> Option<PlatformInput> {
        let (surface, device, contact) = (reading.surface, reading.device, reading.contact);
        let position = reading
            .position
            .and_then(|at| PointerPosition::try_new(Point::new(at.x, at.y)).ok())
            .or_else(|| Some(self.position(surface, device, contact)?.0))?;
        let mut info = self
            .pointer(surface, device, contact)
            .unwrap_or_else(primary_mouse_info);
        if reading.phase.is_some() && device.is_none() {
            info.device = None;
        }
        let mut scroll = ScrollEvent::new(info, reading.time, position, reading.delta)
            .with_precision(reading.precision)
            .with_inversion(reading.inversion)
            .with_modifiers(reading.modifiers);
        if let Some(phase) = reading.phase {
            scroll = scroll.with_phase(phase);
        }
        Some(PlatformInput::Pointer(PointerEvent::Scroll(scroll)))
    }
}
