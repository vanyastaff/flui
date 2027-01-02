//! AppKit input translated into the owned pointer vocabulary.
//!
//! Each `NSEvent` is copied into a plain [`NativeReading`] and assembled by
//! the shared [`pointer_assembly`](crate::input::assembly): mouse
//! chords belong to the receiving view; trackpad magnify and rotate components
//! share one cumulative session. Two-finger scroll remains scroll, retaining
//! the native finger/momentum phase and delta precision; fingers resting
//! before it are a touchpad hold (`resting`).

use std::num::NonZeroU8;
use std::time::Duration;

use flui_foundation::PressId;
use flui_foundation::geometry::Point;
use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};
use flui_platform::input::pointer::{
    MotionAcceleration, MotionDelta, PanZoomEvent, PenTool, PointerButton, PointerButtons,
    PointerEvent, PointerKind, PointerPosition, ScrollInversion, ScrollPhase, SmartZoomEvent,
};
use objc2_app_kit::{
    NSEvent, NSEventModifierFlags, NSEventPhase, NSEventSubtype, NSEventType, NSPointingDeviceType,
};
use objc2_foundation::NSProcessInfo;

use crate::input::apple::resting::FingerPhase;
use crate::input::apple::tablet::{PointingDeviceKind, ProximityChange, TabletState};
use crate::input::control_click::ControlClick;
use crate::input::primary_mouse_info;
use crate::owner::apple::key_route::Chord;

use crate::input::assembly::{
    ClockChoice, ContactRegistry, ContactScroll, DecodeError, GestureComponent, GestureDelta,
    GesturePhase, GestureReading, NativeCancel, NativeClock, NativeContact, NativeReading,
    NativeSurface, NativeTime, RawPoint, RawSensors, ReadingAction, ReadingTime, ScrollPhases,
    ScrollReading, SwipeReading, decode,
};
use flui_platform::PlatformInput;

/// The view's cursor.
const MOUSE: NativeContact = NativeContact(0);
/// The view's trackpad gesture session.
const GESTURE: NativeContact = NativeContact(1);
/// Fingers resting on the trackpad.
const HOLD: NativeContact = NativeContact(2);
/// The active tablet stylus.
const PEN: NativeContact = NativeContact(3);

/// Where in its view the events of a surface are read: a window's own content, or the page of a
/// popup of it, which has a view of its own.
#[derive(Clone, Copy)]
pub(super) struct ReadIn {
    pub(super) surface: NativeSurface,
    /// The surface's corner in the view, from the top left, in points.
    pub(super) corner: Point<f64>,
    pub(super) view_height: f64,
}

impl ReadIn {
    /// The point of the surface `event` is at. AppKit counts from the bottom left.
    fn point_of(&self, event: &NSEvent) -> (f64, f64) {
        let at = event.locationInWindow();
        (
            at.x - self.corner.x,
            self.view_height - at.y - self.corner.y,
        )
    }
}

/// Owner-local AppKit input state, committed before callbacks run.
pub(super) struct MacInputState {
    contacts: ContactRegistry,
    scrolling: ScrollPhases,
    resting: crate::input::apple::resting::RestingFingers,
    force: crate::input::apple::force::ForceClick,
    tablet: TabletState,
    control_click: ControlClick,
    /// Keys held down whose key code names no code, with the key each
    /// was pressed as.
    pressed_as: crate::input::keys::PressedAs<u16>,
}

impl Default for MacInputState {
    fn default() -> Self {
        // The uptime and the epoch are read back to back: AppKit timestamps
        // and `Instant` both count the same monotonic uptime.
        let uptime = NSProcessInfo::processInfo().systemUptime();
        let clock = NativeClock::anchored(
            Duration::try_from_secs_f64(uptime).unwrap_or_default(),
            None,
        );
        Self {
            contacts: ContactRegistry::new(clock).with_reserved_contact(MOUSE),
            scrolling: ScrollPhases::default(),
            resting: crate::input::apple::resting::RestingFingers::default(),
            force: crate::input::apple::force::ForceClick::default(),
            tablet: TabletState::default(),
            control_click: ControlClick::default(),
            pressed_as: crate::input::keys::PressedAs::default(),
        }
    }
}

impl MacInputState {
    /// The press and the release of `chord` now, whose key is at `code`.
    pub(super) fn presses(&self, chord: &Chord, code: Code) -> [KeyEvent; 2] {
        let now = NSProcessInfo::processInfo().systemUptime();
        let time = self
            .contacts
            .clock()
            .stamp(
                ReadingTime::coarse(NativeTime::UptimeSeconds(now)),
                ClockChoice::Coarse,
            )
            .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
        [KeyState::Down(KeyPress::First), KeyState::Up].map(|state| {
            KeyEvent::new(state, chord.key.clone(), code, time).with_modifiers(chord.modifiers)
        })
    }

    /// What the move `event` says to the page `read_in` describes as the mouse goes to a native
    /// view: it left, a pen that hovers too.
    pub(super) fn convert_as_left(
        &mut self,
        event: &NSEvent,
        read_in: ReadIn,
    ) -> Vec<PlatformInput> {
        let time = ReadingTime::coarse(NativeTime::UptimeSeconds(event.timestamp()));
        let is_pen = event.subtype() == NSEventSubtype::TabletPoint;
        let (contact, kind) = if is_pen {
            let tool = self.tablet.active_tool().unwrap_or(PenTool::Tip);
            (PEN, PointerKind::Pen { tool })
        } else {
            (MOUSE, PointerKind::Mouse)
        };
        let (x, y) = read_in.point_of(event);
        let reading = NativeReading::new(contact, kind, ReadingAction::Leave, time)
            .with_primary(true)
            .with_modifiers(extract_modifiers(event))
            .on(read_in.surface)
            .at_logical(x, y);
        decode(&mut self.contacts, &reading)
            .unwrap_or_else(DecodeError::into_inputs)
            .into_vec()
    }

    /// What `event`, delivered to the view `read_in` describes,
    /// carries; while its window holds the pointer `locked`, a mouse
    /// move or drag carries the mouse's motion instead.
    pub(super) fn convert(
        &mut self,
        event: &NSEvent,
        read_in: ReadIn,
        locked: bool,
    ) -> Vec<PlatformInput> {
        let reading_time = ReadingTime::coarse(NativeTime::UptimeSeconds(event.timestamp()));
        let time = self
            .contacts
            .clock()
            .stamp(reading_time, ClockChoice::Coarse)
            .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
        let event_type = event.r#type();
        if event_type == NSEventType::KeyDown || event_type == NSEventType::KeyUp {
            let key_code = event.keyCode();
            let code = super::keyboard::physical_key(event);
            let key = KeyEvent::new(
                if event_type == NSEventType::KeyDown && event.isARepeat() {
                    KeyState::Down(KeyPress::AutoRepeat)
                } else if event_type == NSEventType::KeyDown {
                    KeyState::Down(KeyPress::First)
                } else {
                    KeyState::Up
                },
                extract_key(event, code),
                code,
                time,
            )
            .with_location(crate::input::keys::location_for_code(code))
            .with_modifiers(extract_modifiers(event));
            return vec![PlatformInput::Keyboard(
                self.pressed_as.settle(Some(key_code), key),
            )];
        }
        if event_type == NSEventType::FlagsChanged {
            let code = super::keyboard::physical_key(event);
            let Some(down) =
                crate::input::apple::keys::modifier_down(code, event.modifierFlags().bits())
            else {
                return Vec::new();
            };
            let Some(key) = crate::input::apple::keys::named_key(code) else {
                return Vec::new();
            };
            return vec![PlatformInput::Keyboard(
                KeyEvent::new(
                    if down {
                        KeyState::Down(KeyPress::First)
                    } else {
                        KeyState::Up
                    },
                    key,
                    code,
                    time,
                )
                .with_location(crate::input::keys::location_for_code(code))
                .with_modifiers(extract_modifiers(event)),
            )];
        }
        if locked {
            if matches!(
                event_type,
                NSEventType::MouseMoved
                    | NSEventType::LeftMouseDragged
                    | NSEventType::RightMouseDragged
                    | NSEventType::OtherMouseDragged
            ) {
                return self.locked_motion(event, read_in.surface, reading_time);
            }
            if event_type == NSEventType::Pressure {
                // The click's pressure stage still moves on; the move
                // a pressure event carries is no move while locked.
                let _pressure = self.force.pressure_event(event.stage(), event.pressure());
                return Vec::new();
            }
        }
        let modifiers = extract_modifiers(event);
        let ReadIn { surface, .. } = read_in;
        let (x, y) = read_in.point_of(event);
        let placed = |reading: NativeReading| {
            let reading = reading.on(surface);
            if x.is_finite() && y.is_finite() {
                reading.at_logical(x, y)
            } else {
                reading
            }
        };
        let mouse = |action| {
            placed(
                NativeReading::new(MOUSE, PointerKind::Mouse, action, reading_time)
                    .with_primary(true)
                    .with_modifiers(modifiers),
            )
        };
        let pen_reading = |action, tool: PenTool, with_sensors: bool| {
            let reading = placed(
                NativeReading::new(PEN, PointerKind::Pen { tool }, action, reading_time)
                    .with_primary(true)
                    .with_modifiers(modifiers),
            );
            if with_sensors {
                let tilt = event.tilt();
                reading.with_sensors(crate::input::apple::tablet::sensors(
                    event.pressure(),
                    event.tangentialPressure(),
                    tilt.x,
                    tilt.y,
                    event.rotation(),
                ))
            } else {
                reading
            }
        };
        let is_mouse_like = matches!(
            event_type,
            NSEventType::LeftMouseDown
                | NSEventType::RightMouseDown
                | NSEventType::OtherMouseDown
                | NSEventType::LeftMouseUp
                | NSEventType::RightMouseUp
                | NSEventType::OtherMouseUp
                | NSEventType::MouseMoved
                | NSEventType::LeftMouseDragged
                | NSEventType::RightMouseDragged
                | NSEventType::OtherMouseDragged
        );
        let is_tablet_proximity = event_type == NSEventType::TabletProximity
            || (is_mouse_like && event.subtype() == NSEventSubtype::TabletProximity);
        if is_tablet_proximity {
            let kind = match event.pointingDeviceType() {
                NSPointingDeviceType::Pen => PointingDeviceKind::Pen,
                NSPointingDeviceType::Eraser => PointingDeviceKind::Eraser,
                _ => PointingDeviceKind::Other,
            };
            let change =
                self.tablet
                    .proximity(event.isEnteringProximity(), event.pointingDeviceID(), kind);
            let reading = match change {
                ProximityChange::Entered(tool) => pen_reading(ReadingAction::Enter, tool, false),
                ProximityChange::Left(tool) => pen_reading(ReadingAction::Leave, tool, false),
                ProximityChange::Unchanged => return Vec::new(),
            };
            return decode(&mut self.contacts, &reading)
                .unwrap_or_else(DecodeError::into_inputs)
                .into_vec();
        }
        if event_type == NSEventType::TabletPoint {
            let tool = self.tablet.active_tool().unwrap_or(PenTool::Tip);
            let reading = pen_reading(ReadingAction::Move, tool, true);
            return decode(&mut self.contacts, &reading)
                .unwrap_or_else(DecodeError::into_inputs)
                .into_vec();
        }
        let is_tablet_point = is_mouse_like && event.subtype() == NSEventSubtype::TabletPoint;
        let active_pen = is_tablet_point.then(|| self.tablet.active_tool().unwrap_or(PenTool::Tip));
        let pointer_reading = |action| match active_pen {
            Some(tool) => pen_reading(action, tool, true),
            None => mouse(action),
        };
        let reading = if event_type == NSEventType::MouseEntered {
            mouse(ReadingAction::Enter)
        } else if event_type == NSEventType::MouseExited {
            mouse(ReadingAction::Leave)
        } else if event_type == NSEventType::MouseCancelled {
            mouse(ReadingAction::Cancel(NativeCancel::Platform))
        } else if matches!(
            event_type,
            NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown
        ) {
            let Some(button) = mouse_button(event.buttonNumber()) else {
                return Vec::new();
            };
            self.force.reset();
            let mut press = pointer_reading(ReadingAction::Press(button));
            if let Ok(count) = u8::try_from(event.clickCount())
                && let Some(count) = NonZeroU8::new(count)
            {
                press = press.with_click_count(count);
            }
            press
        } else if matches!(
            event_type,
            NSEventType::LeftMouseUp | NSEventType::RightMouseUp | NSEventType::OtherMouseUp
        ) {
            let Some(button) = mouse_button(event.buttonNumber()) else {
                return Vec::new();
            };
            self.force.reset();
            pointer_reading(ReadingAction::Release(button))
        } else if event_type == NSEventType::MouseMoved {
            // AppKit sends a plain move only while no button is held
            // (a held one makes it a drag), so the move itself says
            // the set is empty, as of the event: a release lost while
            // focus was elsewhere ends the press here instead of
            // swallowing the next one.
            pointer_reading(ReadingAction::Move).with_buttons(PointerButtons::NONE)
        } else if matches!(
            event_type,
            NSEventType::LeftMouseDragged
                | NSEventType::RightMouseDragged
                | NSEventType::OtherMouseDragged
                | NSEventType::Pressure
        ) {
            if let Some(tool) = active_pen {
                pen_reading(ReadingAction::Move, tool, true)
            } else {
                // AppKit pressure stages have separate normalized curves: the
                // click keeps its first stage's reading, carried onto the drags
                // between pressure events (`force`).
                let pressure = if event_type == NSEventType::Pressure {
                    self.force.pressure_event(event.stage(), event.pressure())
                } else {
                    self.force.drag()
                };
                mouse(ReadingAction::Move).with_sensors(RawSensors {
                    pressure,
                    ..RawSensors::default()
                })
            }
        } else if event_type == NSEventType::SmartMagnify {
            let Ok(position) =
                PointerPosition::try_new(flui_foundation::geometry::Point::new(x, y))
            else {
                return Vec::new();
            };
            let pointer = self
                .contacts
                .pointer(surface, None, GESTURE)
                .unwrap_or_else(primary_mouse_info);
            return vec![PlatformInput::Pointer(PointerEvent::SmartZoom(
                SmartZoomEvent::new(pointer, time, position).with_modifiers(modifiers),
            ))];
        } else if event_type == NSEventType::Swipe {
            // AppKit reports discrete 3-finger swipes with deltaX > 0 for left
            // and deltaY > 0 for up; FLUI swipe travel is positive right/down.
            let dx = -event.deltaX();
            let dy = -event.deltaY();
            if (!dx.is_finite() || !dy.is_finite()) || (dx == 0.0 && dy == 0.0) {
                return Vec::new();
            }
            let fingers = NonZeroU8::new(3).expect("nonzero finger count");
            let mut out = Vec::new();
            for (phase, sx, sy) in [
                (GesturePhase::Began, 0.0, 0.0),
                (GesturePhase::Changed, dx, dy),
                (GesturePhase::Ended, 0.0, 0.0),
            ] {
                let swipe_reading = NativeReading::new(
                    GESTURE,
                    PointerKind::Trackpad,
                    ReadingAction::Swipe(SwipeReading {
                        fingers,
                        phase,
                        dx: sx,
                        dy: sy,
                    }),
                    reading_time,
                )
                .on(surface)
                .with_primary(true)
                .at_logical(x, y)
                .with_modifiers(modifiers);
                out.extend(
                    decode(&mut self.contacts, &swipe_reading)
                        .unwrap_or_else(DecodeError::into_inputs),
                );
            }
            return out;
        } else if event_type == NSEventType::ScrollWheel {
            return self.scroll(event, (time, reading_time), (surface, x, y), modifiers);
        } else if let Some((component, delta)) = gesture_component(event, event_type) {
            let phase = if event_type == NSEventType::BeginGesture {
                NSEventPhase::Began
            } else if event_type == NSEventType::EndGesture {
                NSEventPhase::Ended
            } else {
                event.phase()
            };
            return self
                .gesture(
                    component,
                    phase,
                    delta,
                    (surface, x, y),
                    reading_time,
                    modifiers,
                )
                .into_iter()
                .map(|event| PlatformInput::Pointer(PointerEvent::PanZoom(event)))
                .collect();
        } else {
            return Vec::new();
        };
        let reading = self.control_click.read(reading, locked);
        decode(&mut self.contacts, &reading)
            .unwrap_or_else(DecodeError::into_inputs)
            .into_vec()
    }

    /// A mouse move or drag while the window holds the pointer
    /// locked: the event's deltas, which AppKit reports after the
    /// user's pointer speed and acceleration, in points, right and
    /// down positive, as the locked pointer's motion at the place it
    /// rests. A motion of nothing delivers nothing.
    fn locked_motion(
        &self,
        event: &NSEvent,
        surface: NativeSurface,
        time: ReadingTime,
    ) -> Vec<PlatformInput> {
        let (dx, dy) = (event.deltaX(), event.deltaY());
        if dx == 0.0 && dy == 0.0 {
            return Vec::new();
        }
        let Ok(delta) = MotionDelta::try_new(dx, dy) else {
            return Vec::new();
        };
        self.contacts
            .raw_motion(
                surface,
                None,
                MOUSE,
                time,
                delta,
                MotionAcceleration::System,
            )
            .into_iter()
            .collect()
    }

    /// Whether the press `press` is held.
    pub(super) fn holds(&self, press: PressId) -> bool {
        self.contacts.press_origin(press).is_some()
    }

    /// The window resigned key: cancel every contact and gesture on `surface`
    /// with [`NativeCancel::FocusLost`] and reset stale native input state.
    pub(super) fn focus_lost(&mut self, surface: NativeSurface) -> Vec<PlatformInput> {
        let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
        self.scrolling.cancel_surface(surface);
        self.control_click.forget(surface);
        self.resting = crate::input::apple::resting::RestingFingers::default();
        self.force.reset();
        self.tablet = TabletState::default();
        self.pressed_as = crate::input::keys::PressedAs::default();
        (self.contacts).cancel_surface(surface, time, NativeCancel::FocusLost)
    }

    /// `surface` goes away: what is held or touched on it ends as cancelled, at the event being
    /// handled.
    pub(super) fn cancel_surface(&mut self, surface: NativeSurface) -> Vec<PlatformInput> {
        let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
        self.scrolling.cancel_surface(surface);
        self.control_click.forget(surface);
        (self.contacts).cancel_surface(surface, time, NativeCancel::CaptureLost)
    }

    fn scroll(
        &mut self,
        event: &NSEvent,
        (time, reading_time): (EventTime, ReadingTime),
        (surface, x, y): (NativeSurface, f64, f64),
        modifiers: Modifiers,
    ) -> Vec<PlatformInput> {
        let (phase, momentum) = (event.phase(), event.momentumPhase());
        // Fingers that come to rest begin a hold, which stops a fling
        // in progress as the platform's own momentum would stop.
        let fingers = if phase == NSEventPhase::MayBegin {
            FingerPhase::MayBegin
        } else if phase == NSEventPhase::Began {
            FingerPhase::Began
        } else if phase == NSEventPhase::Cancelled {
            FingerPhase::Cancelled
        } else {
            FingerPhase::Other
        };
        let step = self.resting.step(fingers, momentum != NSEventPhase::None);
        let mut out = Vec::new();
        if let Some(hold) = step.hold {
            let reading = NativeReading::new(
                HOLD,
                PointerKind::Trackpad,
                ReadingAction::Hold(hold),
                reading_time,
            )
            .with_primary(true)
            .with_modifiers(modifiers)
            .on(surface)
            .at_logical(x, y);
            out.extend(
                decode(&mut self.contacts, &reading).unwrap_or_else(DecodeError::into_inputs),
            );
        }
        if step.consumed {
            return out;
        }
        let precise = event.hasPreciseScrollingDeltas();
        let owned = scroll_phase(&mut self.scrolling, surface, phase, momentum, precise);
        // A phased event the grammar declines (a cancel of a gesture
        // that never began) moved nothing: it is no wheel tick either.
        let phased = phase != NSEventPhase::None || momentum != NSEventPhase::None;
        if owned.is_none() && phased {
            return out;
        }
        let Some((delta, precision)) = crate::input::apple::wheel::step(
            owned,
            precise,
            event.scrollingDeltaX(),
            event.scrollingDeltaY(),
        ) else {
            return out;
        };
        // The deltas are already in content terms; natural scrolling
        // is AppKit's own reversal of the device's direction.
        let inversion = if event.isDirectionInvertedFromDevice() {
            ScrollInversion::InvertedFromDevice
        } else {
            ScrollInversion::FromDevice
        };
        out.extend(self.contacts.scroll(&ContactScroll {
            surface,
            device: None,
            contact: MOUSE,
            position: Some(RawPoint { x, y }),
            phase: owned,
            delta,
            precision,
            inversion,
            time,
            modifiers,
        }));
        out
    }

    /// One trackpad gesture component at view point `(x, y)`; a non-finite
    /// point keeps the gesture's last one.
    fn gesture(
        &mut self,
        component: GestureComponent,
        phase: NSEventPhase,
        delta: GestureDelta,
        (surface, x, y): (NativeSurface, f64, f64),
        time: ReadingTime,
        modifiers: Modifiers,
    ) -> Vec<PanZoomEvent> {
        let phase = if phase.contains(NSEventPhase::Cancelled) {
            GesturePhase::Cancelled
        } else if phase.contains(NSEventPhase::Began) {
            GesturePhase::Began
        } else if phase.contains(NSEventPhase::Ended) {
            GesturePhase::Ended
        } else {
            GesturePhase::Changed
        };
        let mut reading = NativeReading::new(
            GESTURE,
            PointerKind::Trackpad,
            ReadingAction::Gesture(GestureReading {
                component,
                phase,
                delta,
                with_next: false,
            }),
            time,
        )
        .with_primary(true)
        .with_modifiers(modifiers)
        .on(surface);
        if x.is_finite() && y.is_finite() {
            reading = reading.at_logical(x, y);
        }
        decode(&mut self.contacts, &reading)
            .unwrap_or_else(DecodeError::into_inputs)
            .into_iter()
            .filter_map(|input| match input {
                PlatformInput::Pointer(PointerEvent::PanZoom(event)) => Some(event),
                _ => None,
            })
            .collect()
    }
}

/// The gesture component an AppKit gesture event reports, with its change.
fn gesture_component(
    event: &NSEvent,
    event_type: NSEventType,
) -> Option<(GestureComponent, GestureDelta)> {
    if event_type == NSEventType::BeginGesture || event_type == NSEventType::EndGesture {
        Some((GestureComponent::Session, GestureDelta::None))
    } else if event_type == NSEventType::Magnify {
        Some((
            GestureComponent::Scale,
            GestureDelta::Scale(1.0 + event.magnification()),
        ))
    } else if event_type == NSEventType::Rotate {
        // AppKit reports counterclockwise degrees; owned rotation is clockwise radians.
        Some((
            GestureComponent::Rotation,
            GestureDelta::Rotation(-f64::from(event.rotation()).to_radians()),
        ))
    } else {
        None
    }
}

fn mouse_button(number: isize) -> Option<PointerButton> {
    // Native numbers are zero-based; FLUI reserves six for the pen eraser tool.
    let number = match number {
        0..=4 => number + 1,
        5..=30 => number + 2,
        _ => return None,
    };
    PointerButton::try_from(u8::try_from(number).ok()?).ok()
}

/// An AppKit phase as the shared grammar's plain phase; `None` for
/// `MayBegin` and no phase.
fn native_phase(phase: NSEventPhase) -> Option<GesturePhase> {
    if phase.contains(NSEventPhase::Cancelled) {
        Some(GesturePhase::Cancelled)
    } else if phase.contains(NSEventPhase::Ended) {
        Some(GesturePhase::Ended)
    } else if phase.contains(NSEventPhase::Began) {
        Some(GesturePhase::Began)
    } else if phase.contains(NSEventPhase::Changed) || phase.contains(NSEventPhase::Stationary) {
        Some(GesturePhase::Changed)
    } else {
        None
    }
}

/// The owned phase of an AppKit scroll through the shared grammar
/// (ADR-0217 §4): a two-finger pan is a phased scroll, momentum is
/// `Momentum*`.
fn scroll_phase(
    phases: &mut ScrollPhases,
    surface: NativeSurface,
    phase: NSEventPhase,
    momentum: NSEventPhase,
    precise: bool,
) -> Option<ScrollPhase> {
    let reading = ScrollReading {
        fingers: native_phase(phase),
        momentum: native_phase(momentum),
        precise,
    };
    phases.phase(surface, None, reading)
}

fn extract_key(event: &NSEvent, code: Code) -> Key {
    // A key that types no text is named by where it is.
    if let Some(named) = crate::input::apple::keys::named_key(code) {
        return named;
    }

    // `characters` is `None` only when the event has no character mapping;
    // objc2 models the NSString as retained, so there is no null to test.
    let Some(chars) = event.characters() else {
        return Key::Named(NamedKey::Unidentified);
    };

    let chars = chars.to_string();
    let ignoring = event
        .charactersIgnoringModifiers()
        .map_or_default(|ignoring| ignoring.to_string());
    let control = event
        .modifierFlags()
        .contains(NSEventModifierFlags::Control);
    let typed = crate::input::apple::keys::typed_text(&chars, &ignoring, control);
    if typed.is_empty() {
        return Key::Named(NamedKey::Unidentified);
    }
    Key::character(typed)
}

/// The modifiers `event` states.
fn extract_modifiers(event: &NSEvent) -> Modifiers {
    crate::input::apple::keys::modifiers_of_flags(event.modifierFlags().0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_scroll_phases_preserve_momentum_and_unphased_wheels() {
        for (phase, momentum, expected) in [
            (NSEventPhase::None, NSEventPhase::None, None),
            (NSEventPhase::MayBegin, NSEventPhase::None, None),
            (
                NSEventPhase::Began,
                NSEventPhase::None,
                Some(ScrollPhase::Began),
            ),
            (
                NSEventPhase::Changed,
                NSEventPhase::None,
                Some(ScrollPhase::Changed),
            ),
            (
                NSEventPhase::Ended,
                NSEventPhase::None,
                Some(ScrollPhase::Ended),
            ),
            (NSEventPhase::Cancelled, NSEventPhase::None, None),
            (
                NSEventPhase::None,
                NSEventPhase::Began,
                Some(ScrollPhase::MomentumBegan),
            ),
            (
                NSEventPhase::None,
                NSEventPhase::Changed,
                Some(ScrollPhase::MomentumChanged),
            ),
            (
                NSEventPhase::Ended,
                NSEventPhase::Ended,
                Some(ScrollPhase::MomentumEnded),
            ),
        ] {
            assert_eq!(
                scroll_phase(
                    &mut ScrollPhases::default(),
                    NativeSurface::default(),
                    phase,
                    momentum,
                    true
                ),
                expected
            );
        }
    }

    #[test]
    fn native_pinch_and_rotation_share_one_cumulative_gesture() {
        use GestureComponent::{Rotation, Scale, Session};
        use flui_platform::input::pointer::PanZoomPhase;
        let mut state = MacInputState::default();
        let at = (NativeSurface::default(), 10.25, 20.5);
        let time = ReadingTime::coarse(NativeTime::UptimeSeconds(1.0));
        let modifiers = Modifiers::NONE;
        let mut gesture =
            |component, phase, delta| state.gesture(component, phase, delta, at, time, modifiers);
        assert_eq!(
            gesture(Scale, NSEventPhase::Changed, GestureDelta::Scale(1.1)),
            []
        );
        let first = gesture(Scale, NSEventPhase::Began, GestureDelta::Scale(1.1));
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].phase, PanZoomPhase::Start);
        assert_eq!(
            first[0].position.get(),
            flui_foundation::geometry::Point::new(10.25, 20.5)
        );
        let id = first[0].pointer().id;
        let joined = gesture(
            Rotation,
            NSEventPhase::Began,
            GestureDelta::Rotation(-std::f64::consts::FRAC_PI_6),
        );
        assert_eq!(joined.len(), 1);
        let PanZoomPhase::Update(transform) = joined[0].phase else {
            panic!("update")
        };
        assert_eq!(joined[0].pointer().id, id);
        assert_eq!(transform.scale(), 1.1);
        assert_eq!(transform.rotation(), -std::f64::consts::FRAC_PI_6);
        let ended_component = gesture(Scale, NSEventPhase::Ended, GestureDelta::Scale(1.2));
        assert_eq!(ended_component.len(), 1);
        let last = gesture(
            Rotation,
            NSEventPhase::Ended,
            GestureDelta::Rotation(-std::f64::consts::FRAC_PI_6),
        );
        assert_eq!(last.len(), 2);
        let PanZoomPhase::Update(transform) = last[0].phase else {
            panic!("update")
        };
        assert!((transform.scale() - 1.32).abs() < 1e-12);
        assert_eq!(transform.rotation(), -std::f64::consts::FRAC_PI_3);
        assert_eq!(last[1].phase, PanZoomPhase::End);
        assert_eq!(last[1].pointer().id, id);
        let next = gesture(Scale, NSEventPhase::Began, GestureDelta::Scale(1.0));
        assert_ne!(next[0].pointer().id, id);
        let cancelled = gesture(
            Scale,
            NSEventPhase::Cancelled,
            GestureDelta::Scale(f64::NAN),
        );
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0].phase, PanZoomPhase::Cancelled);
        assert_eq!(
            gesture(Scale, NSEventPhase::Changed, GestureDelta::Scale(1.1)),
            []
        );
        let outer = gesture(Session, NSEventPhase::Began, GestureDelta::None);
        assert_eq!(outer.len(), 1);
        let outer_id = outer[0].pointer().id;
        gesture(Scale, NSEventPhase::Began, GestureDelta::Scale(1.1));
        assert_eq!(
            gesture(Scale, NSEventPhase::Ended, GestureDelta::Scale(1.0)),
            []
        );
        let rotation = gesture(Rotation, NSEventPhase::Began, GestureDelta::Rotation(0.1));
        assert_eq!(rotation.len(), 1);
        assert_eq!(rotation[0].pointer().id, outer_id);
        gesture(Rotation, NSEventPhase::Ended, GestureDelta::None);
        let end = gesture(Session, NSEventPhase::Ended, GestureDelta::None);
        assert_eq!(end.len(), 1);
        assert_eq!(end[0].phase, PanZoomPhase::End);
        assert_eq!(end[0].pointer().id, outer_id);
    }
}
