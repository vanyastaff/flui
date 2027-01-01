//! UIKit touch and Pencil readings in the owned input vocabulary.
//!
//! Each `UITouch` is copied into a plain [`NativeReading`] and assembled by the
//! shared [`pointer_assembly`](crate::input::assembly); touch identity
//! and primary admission belong to the receiving view. UIKit reports force
//! only for Pencil or a force-capable trait environment; unsupported force
//! remains absent. Native timestamps keep their uptime on the process
//! timeline.

// A gesture recognizer's state is read through an Objective-C message,
// which has no safe wrapper.
#![expect(
    unsafe_code,
    reason = "a gesture recognizer's state is read through an Objective-C message, which has no safe wrapper"
)]

use std::time::Duration;

use flui_platform::EventTime;
use flui_platform::input::keyboard::{KeyEvent, Modifiers};
use flui_platform::input::pointer::{
    MotionAcceleration, MotionDelta, PenOrientation, PenTool, PointerButton, PointerButtons,
    PointerKind, ScrollInversion,
};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_foundation::NSObjectProtocol;
use objc2_foundation::NSProcessInfo;
use objc2_ui_kit::{
    UIEvent, UIForceTouchCapability, UIGestureRecognizerState, UIHoverGestureRecognizer,
    UIKeyModifierFlags, UIPress, UITouch, UITouchType, UITraitEnvironment, UIView,
};

use crate::input::apple::indirect::IndirectGestures;
use crate::input::assembly::{
    ClockChoice, ContactRegistry, ContactScroll, DecodeError, GestureComponent, GestureDelta,
    GesturePhase, GestureReading, MoveBatch, NativeCancel, NativeClock, NativeContact,
    NativeReading, NativeSurface, NativeTime, PenAngles, RawPoint, RawSensors, ReadingAction,
    ReadingTime, ScrollPhases, ScrollReading, decode,
};
use crate::owner::apple::ios::{TouchPhase, TrackpadGesture, ViewTouches};
use flui_foundation::PressId;
use flui_platform::PlatformInput;

/// How far from the place UIKit names a lifted finger may be, in points: the slop a finger at rest
/// keeps to, since one past it is dragging already.
const LIFT_REACH: f64 = 18.0;

/// The view's touches are its input's: each view keeps its own contacts.
impl ViewTouches for TouchInputState {
    fn touch(
        &mut self,
        touch: &UITouch,
        phase: TouchPhase,
        event: Option<&UIEvent>,
    ) -> Vec<PlatformInput> {
        self.convert(touch, phase, event)
    }

    fn hover(
        &mut self,
        recognizer: &UIHoverGestureRecognizer,
        view: &UIView,
        stamp: Option<f64>,
    ) -> Vec<PlatformInput> {
        TouchInputState::hover(self, recognizer, view, stamp)
    }

    fn trackpad(
        &mut self,
        gesture: TrackpadGesture,
        state: isize,
        location: (f64, f64),
        stamp: Option<f64>,
        modifiers: Modifiers,
    ) -> Vec<PlatformInput> {
        TouchInputState::trackpad(self, gesture, state, location, stamp, modifiers)
    }

    fn press_near(&self, at: (f64, f64)) -> Option<PressId> {
        self.contacts
            .press_near(NativeSurface::default(), at, LIFT_REACH)
    }

    /// GameController reports the mouse's own counts, before the
    /// system's pointer speed (the lock owner skips a motion of nothing,
    /// `pointer_lock::locked_delta`).
    fn locked_motion(&mut self, (dx, dy): (f64, f64)) -> Vec<PlatformInput> {
        let Ok(delta) = MotionDelta::try_new(dx, dy) else {
            return Vec::new();
        };
        self.contacts
            .raw_motion(
                NativeSurface::default(),
                None,
                CURSOR,
                ReadingTime::epoch(EventTime::from_nanos(crate::input::event_timestamp_ns())),
                delta,
                MotionAcceleration::None,
            )
            .into_iter()
            .collect()
    }

    fn press(
        &mut self,
        press: &UIPress,
        phase: crate::input::apple::ios_keys::PressPhase,
        mtm: MainThreadMarker,
    ) -> Option<(isize, KeyEvent)> {
        TouchInputState::press(self, press, phase, mtm)
    }

    fn focus_lost(&mut self) -> Vec<PlatformInput> {
        TouchInputState::focus_lost(self)
    }
}

/// The primary Pencil: its hover and its contact share one native contact.
const PENCIL: NativeContact = NativeContact(0);
/// The indirect pointer (a trackpad or mouse cursor): keeps the reserved
/// identity one (`RESERVED_POINTER`) so trackpad scrolls and locked raw motion
/// share its `PointerId` before and after cursor hover opens.
const CURSOR: NativeContact = NativeContact(1);
/// The trackpad's pinch and rotation, one session. A touch's contact is
/// its address, which is never 2.
const TRACKPAD: NativeContact = NativeContact(2);

/// Contacts admitted by one UIKit view; no address arithmetic mints identities.
pub(crate) struct TouchInputState {
    contacts: ContactRegistry,
    /// The touch the primary Pencil's contact is, while its tip is down.
    pencil_touch: Option<usize>,
    /// The buttons the indirect pointer currently holds (from `UIEvent.buttonMask`).
    cursor_buttons: PointerButtons,
    /// The trackpad's two-finger scrolls.
    scrolling: ScrollPhases,
    /// The last value each indirect gesture reported.
    indirect: IndirectGestures,
    /// The last translation the mouse wheel's recognizer reported.
    wheel: IndirectGestures,
    /// The coalesced and predicted samples of the move being assembled.
    batch: MoveBatch,
    /// Keys held down whose HID usage names no code, with the key each was
    /// pressed as.
    pressed_as: crate::input::keys::PressedAs<isize>,
}

impl Default for TouchInputState {
    fn default() -> Self {
        // The uptime and the epoch are read back to back: UIKit timestamps and
        // `Instant` both count the same monotonic uptime.
        let uptime = NSProcessInfo::processInfo().systemUptime();
        let clock = NativeClock::anchored(
            Duration::try_from_secs_f64(uptime).unwrap_or_default(),
            None,
        );
        Self {
            contacts: ContactRegistry::new(clock).with_reserved_contact(CURSOR),
            pencil_touch: None,
            cursor_buttons: PointerButtons::NONE,
            scrolling: ScrollPhases::default(),
            indirect: IndirectGestures::default(),
            wheel: IndirectGestures::default(),
            batch: MoveBatch::new(),
            pressed_as: crate::input::keys::PressedAs::default(),
        }
    }
}

impl TouchInputState {
    /// Cancel all open contacts, trackpad gestures, and transient press state
    /// when the scene loses focus or moves to the background.
    pub(crate) fn focus_lost(&mut self) -> Vec<PlatformInput> {
        let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
        let surface = NativeSurface::default();
        self.pencil_touch = None;
        self.cursor_buttons = PointerButtons::NONE;
        self.indirect = IndirectGestures::default();
        self.wheel = IndirectGestures::default();
        self.pressed_as = crate::input::keys::PressedAs::default();
        self.scrolling.cancel_surface(surface);
        self.contacts
            .cancel_surface(surface, time, NativeCancel::FocusLost)
    }
}

impl TouchInputState {
    /// The key event of a hardware keyboard `UIPress`, with its HID usage.
    pub(crate) fn press(
        &mut self,
        press: &UIPress,
        phase: crate::input::apple::ios_keys::PressPhase,
        mtm: MainThreadMarker,
    ) -> Option<(isize, KeyEvent)> {
        let key = press.key(mtm)?;
        let reading_time = ReadingTime::coarse(NativeTime::UptimeSeconds(press.timestamp()));
        let time = self
            .contacts
            .clock()
            .stamp(reading_time, ClockChoice::Coarse)
            .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
        let usage = key.keyCode().0;
        let characters = key.characters().to_string();
        let ignoring = key.charactersIgnoringModifiers().to_string();
        let modifier_flags = key.modifierFlags().0.cast_unsigned();
        let event = crate::input::apple::ios_keys::translate_press(
            phase,
            usage,
            &characters,
            &ignoring,
            modifier_flags,
            time,
            &mut self.pressed_as,
        );
        Some((usage, event))
    }

    /// The recognizer is restricted to Stylus at registration; a mouse cannot
    /// acquire Pencil sensors through this path. `stamp` is the uptime of
    /// the event that drove the recognizer: the clock the Pencil's touches
    /// are stamped on, so its hover and its contact share one.
    pub(crate) fn hover(
        &mut self,
        recognizer: &UIHoverGestureRecognizer,
        view: &UIView,
        stamp: Option<f64>,
    ) -> Vec<PlatformInput> {
        if self.pencil_touch.is_some() {
            // Contact samples own this Pencil while its tip is down.
            return Vec::new();
        }
        // SAFETY: UIKit invokes this target with a live gesture recognizer;
        // `state` is its documented enum-valued getter (omitted by the bindings).
        let state: UIGestureRecognizerState = unsafe { msg_send![recognizer, state] };
        let time = match stamp {
            Some(uptime) => ReadingTime::coarse(NativeTime::UptimeSeconds(uptime)),
            None => ReadingTime::epoch(EventTime::from_nanos(crate::input::event_timestamp_ns())),
        };
        let modifiers = modifiers_of_flags(recognizer.modifierFlags());
        let pencil = |action| {
            NativeReading::new(
                PENCIL,
                PointerKind::Pen { tool: PenTool::Tip },
                action,
                time,
            )
            .with_primary(true)
            .with_modifiers(modifiers)
        };
        if state == UIGestureRecognizerState::Ended
            || state == UIGestureRecognizerState::Cancelled
            || state == UIGestureRecognizerState::Failed
        {
            return self.assemble(&pencil(ReadingAction::Leave));
        }
        if state != UIGestureRecognizerState::Began && state != UIGestureRecognizerState::Changed {
            return Vec::new();
        }
        let location = recognizer.locationInView(Some(view));
        let mut sensors = RawSensors::default();
        // Pencil hover angles were added after UIHoverGestureRecognizer itself.
        if recognizer.respondsToSelector(sel!(altitudeAngle))
            && recognizer.respondsToSelector(sel!(azimuthAngleInView:))
        {
            sensors.angles = pen_angles(
                recognizer.altitudeAngle(),
                recognizer.azimuthAngleInView(Some(view)),
            );
        }
        // iOS 16.1+ Pencil hover distance (`zOffset` in [0, 1]).
        if recognizer.respondsToSelector(sel!(zOffset)) {
            // SAFETY: `zOffset` returns `CGFloat` (f64 on 64-bit Apple targets).
            let z: f64 = unsafe { msg_send![recognizer, zOffset] };
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the f32 sensor representation"
            )]
            {
                sensors.hover_distance = Some(z as f32);
            }
        }
        // iOS 17.5+ Apple Pencil Pro barrel roll (`rollAngle` in radians).
        if recognizer.respondsToSelector(sel!(rollAngle)) {
            // SAFETY: `rollAngle` returns `CGFloat` in radians.
            let roll: f64 = unsafe { msg_send![recognizer, rollAngle] };
            sensors.twist_degrees = Some(roll.to_degrees());
        }
        let sensors = sensors.normalize_driver_readings();
        let moved = pencil(ReadingAction::Move)
            .at_logical(location.x, location.y)
            .with_sensors(sensors);
        let mut events = Vec::new();
        if state == UIGestureRecognizerState::Began {
            events.extend(self.assemble(&NativeReading {
                action: ReadingAction::Enter,
                ..moved
            }));
        }
        events.extend(self.assemble(&moved));
        events
    }

    /// An indirect gesture: a two-finger scroll is phased scroll, a pinch
    /// and a rotation are one trackpad session, and the cursor's hover
    /// enters, moves and leaves while no button is held.
    pub(crate) fn trackpad(
        &mut self,
        gesture: TrackpadGesture,
        state: isize,
        (x, y): (f64, f64),
        stamp: Option<f64>,
        modifiers: Modifiers,
    ) -> Vec<PlatformInput> {
        let Some(phase) = crate::input::apple::indirect::phase(state) else {
            return Vec::new();
        };
        let reading_time = match stamp {
            Some(uptime) => ReadingTime::coarse(NativeTime::UptimeSeconds(uptime)),
            None => ReadingTime::epoch(EventTime::from_nanos(crate::input::event_timestamp_ns())),
        };
        let placed = |reading: NativeReading| {
            let reading = reading.with_modifiers(modifiers);
            if x.is_finite() && y.is_finite() {
                reading.at_logical(x, y)
            } else {
                reading
            }
        };
        let (component, delta) = match gesture {
            TrackpadGesture::Scroll { translation } => {
                let (dx, dy) = self.indirect.translate(phase, translation);
                return self.trackpad_scroll(
                    true,
                    phase,
                    (dx, dy),
                    (x, y),
                    reading_time,
                    modifiers,
                );
            }
            TrackpadGesture::Wheel { translation } => {
                let (dx, dy) = self.wheel.translate(phase, translation);
                return self.trackpad_scroll(
                    false,
                    phase,
                    (dx, dy),
                    (x, y),
                    reading_time,
                    modifiers,
                );
            }
            TrackpadGesture::Pinch { scale } => (
                GestureComponent::Scale,
                GestureDelta::Scale(self.indirect.scale(phase, scale)),
            ),
            TrackpadGesture::Rotation { radians } => (
                GestureComponent::Rotation,
                GestureDelta::Rotation(self.indirect.rotate(phase, radians)),
            ),
            TrackpadGesture::Hover => {
                // A held button makes the cursor's moves the press's own.
                if !self.cursor_buttons.is_empty() {
                    return Vec::new();
                }
                let cursor = |action| {
                    placed(
                        NativeReading::new(CURSOR, PointerKind::Mouse, action, reading_time)
                            .with_primary(true),
                    )
                };
                return match phase {
                    GesturePhase::Began => {
                        let mut events = self.assemble(&cursor(ReadingAction::Enter));
                        events.extend(self.assemble(&cursor(ReadingAction::Move)));
                        events
                    }
                    GesturePhase::Changed => self.assemble(&cursor(ReadingAction::Move)),
                    GesturePhase::Ended | GesturePhase::Cancelled => {
                        self.assemble(&cursor(ReadingAction::Leave))
                    }
                };
            }
        };
        let reading = placed(
            NativeReading::new(
                TRACKPAD,
                PointerKind::Trackpad,
                ReadingAction::Gesture(GestureReading {
                    component,
                    phase,
                    delta,
                    with_next: false,
                }),
                reading_time,
            )
            .with_primary(true),
        );
        self.assemble(&reading)
    }

    /// One step of a scroll, `delta` in view points the content moves:
    /// a trackpad's two fingers are precise and phased, a mouse wheel's
    /// notches are neither, so no notch opens a trackpad contact.
    fn trackpad_scroll(
        &mut self,
        precise: bool,
        phase: GesturePhase,
        (dx, dy): (f64, f64),
        (x, y): (f64, f64),
        reading_time: ReadingTime,
        modifiers: Modifiers,
    ) -> Vec<PlatformInput> {
        let owned = if precise {
            let Some(owned) = self.scrolling.phase(
                NativeSurface::default(),
                None,
                ScrollReading::fingers(phase, true),
            ) else {
                return Vec::new();
            };
            Some(owned)
        } else {
            // A wheel's recognizer ends where its notches stop; the end
            // moves nothing.
            if !matches!(phase, GesturePhase::Began | GesturePhase::Changed) {
                return Vec::new();
            }
            None
        };
        let step = if precise {
            crate::input::apple::wheel::step(owned, true, dx, dy)
        } else {
            crate::input::apple::wheel::notched_points(dx, dy)
        };
        let Some((delta, precision)) = step else {
            return Vec::new();
        };
        let time = self
            .contacts
            .clock()
            .stamp(reading_time, ClockChoice::Coarse)
            .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
        let scroll = self.contacts.scroll(&ContactScroll {
            surface: NativeSurface::default(),
            device: None,
            contact: CURSOR,
            position: Some(RawPoint { x, y }),
            phase: owned,
            delta,
            precision,
            inversion: ScrollInversion::Unknown,
            time,
            modifiers,
        });
        scroll.into_iter().collect()
    }

    pub(crate) fn convert(
        &mut self,
        touch: &UITouch,
        phase: TouchPhase,
        event: Option<&UIEvent>,
    ) -> Vec<PlatformInput> {
        let address = std::ptr::from_ref(touch) as usize;
        let kind = pointer_kind(touch);
        let contact = if kind == PointerKind::Mouse {
            CURSOR
        } else if self.pencil_touch == Some(address)
            || (phase == TouchPhase::Down
                && matches!(kind, PointerKind::Pen { .. })
                && self.pencil_touch.is_none())
        {
            self.pencil_touch = Some(address);
            PENCIL
        } else {
            NativeContact(address as u64)
        };
        if contact == PENCIL && matches!(phase, TouchPhase::Up | TouchPhase::Cancel) {
            self.pencil_touch = None;
        }
        let view = touch.view();
        let has_force = matches!(kind, PointerKind::Pen { .. })
            || view.as_ref().is_some_and(|view| {
                view.traitCollection().forceTouchCapability() == UIForceTouchCapability::Available
            });
        let modifiers = event.map_or(Modifiers::NONE, |event| {
            modifiers_of_flags(event.modifierFlags())
        });
        let read_with_buttons = |sample: &UITouch, action, buttons: Option<PointerButtons>| {
            let mut reading =
                touch_reading(sample, contact, kind, action, view.as_deref(), has_force)
                    .with_modifiers(modifiers);
            if let Some(buttons) = buttons {
                reading = reading.with_buttons(buttons);
            }
            reading
        };
        if contact == CURSOR {
            let mask = event.map_or(0, |event| event.buttonMask().0);
            let live = crate::input::apple::indirect::buttons(mask);
            let mut events = Vec::new();
            match phase {
                TouchPhase::Cancel => {
                    self.cursor_buttons = PointerButtons::NONE;
                    events.extend(self.assemble(&read_with_buttons(
                        touch,
                        ReadingAction::Cancel(NativeCancel::Platform),
                        Some(PointerButtons::NONE),
                    )));
                }
                TouchPhase::Down => {
                    let target = if live.is_empty() {
                        self.cursor_buttons
                            .with(crate::input::apple::indirect::button(mask))
                    } else {
                        live
                    };
                    let (added, removed) =
                        crate::input::apple::indirect::diff_buttons(self.cursor_buttons, target);
                    if added.is_empty() && removed.is_empty() {
                        let fallback = crate::input::apple::indirect::button(mask);
                        self.cursor_buttons = self.cursor_buttons.with(fallback);
                        events.extend(self.assemble(&read_with_buttons(
                            touch,
                            ReadingAction::Press(fallback),
                            Some(self.cursor_buttons),
                        )));
                    } else {
                        for btn in added {
                            self.cursor_buttons = self.cursor_buttons.with(btn);
                            events.extend(self.assemble(&read_with_buttons(
                                touch,
                                ReadingAction::Press(btn),
                                Some(self.cursor_buttons),
                            )));
                        }
                        for btn in removed {
                            self.cursor_buttons = self.cursor_buttons.without(btn);
                            events.extend(self.assemble(&read_with_buttons(
                                touch,
                                ReadingAction::Release(btn),
                                Some(self.cursor_buttons),
                            )));
                        }
                    }
                }
                TouchPhase::Move => {
                    if !live.is_empty() && live != self.cursor_buttons {
                        let (added, removed) =
                            crate::input::apple::indirect::diff_buttons(self.cursor_buttons, live);
                        for btn in added {
                            self.cursor_buttons = self.cursor_buttons.with(btn);
                            events.extend(self.assemble(&read_with_buttons(
                                touch,
                                ReadingAction::Press(btn),
                                Some(self.cursor_buttons),
                            )));
                        }
                        for btn in removed {
                            self.cursor_buttons = self.cursor_buttons.without(btn);
                            events.extend(self.assemble(&read_with_buttons(
                                touch,
                                ReadingAction::Release(btn),
                                Some(self.cursor_buttons),
                            )));
                        }
                    }
                    let reading =
                        read_with_buttons(touch, ReadingAction::Move, Some(self.cursor_buttons));
                    if let Some(event) = event {
                        let coalesced = event
                            .coalescedTouchesForTouch(touch)
                            .map_or_default(|samples| samples.to_vec());
                        let predicted = event
                            .predictedTouchesForTouch(touch)
                            .map_or_default(|samples| samples.to_vec());
                        events.extend(crate::input::apple::samples::assemble_move(
                            &mut self.contacts,
                            &mut self.batch,
                            &reading,
                            coalesced.iter().map(|sample| {
                                read_with_buttons(
                                    sample,
                                    ReadingAction::Move,
                                    Some(self.cursor_buttons),
                                )
                            }),
                            predicted.iter().map(|sample| {
                                read_with_buttons(
                                    sample,
                                    ReadingAction::Move,
                                    Some(self.cursor_buttons),
                                )
                            }),
                        ));
                    } else {
                        events.extend(self.assemble(&reading));
                    }
                }
                TouchPhase::Up => {
                    // If UIKit still reports the releasing button in `buttonMask`,
                    // release all held buttons on the ending touch.
                    let target = if live == self.cursor_buttons {
                        PointerButtons::NONE
                    } else {
                        live
                    };
                    let (_, removed) =
                        crate::input::apple::indirect::diff_buttons(self.cursor_buttons, target);
                    if removed.is_empty() {
                        self.cursor_buttons = PointerButtons::NONE;
                        events.extend(self.assemble(&read_with_buttons(
                            touch,
                            ReadingAction::Release(PointerButton::PRIMARY),
                            Some(PointerButtons::NONE),
                        )));
                    } else {
                        for btn in removed {
                            self.cursor_buttons = self.cursor_buttons.without(btn);
                            events.extend(self.assemble(&read_with_buttons(
                                touch,
                                ReadingAction::Release(btn),
                                Some(self.cursor_buttons),
                            )));
                        }
                    }
                }
            }
            if matches!(phase, TouchPhase::Up | TouchPhase::Cancel)
                && self.cursor_buttons.is_empty()
                && let Some(view) = &view
            {
                let (at, size) = (touch.locationInView(Some(view)), view.bounds().size);
                if crate::input::apple::indirect::is_outside(
                    (at.x, at.y),
                    (size.width, size.height),
                ) {
                    events.extend(self.assemble(&read_with_buttons(
                        touch,
                        ReadingAction::Leave,
                        None,
                    )));
                }
            }
            return events;
        }
        let action = match phase {
            TouchPhase::Down => ReadingAction::Press(PointerButton::PRIMARY),
            TouchPhase::Move => ReadingAction::Move,
            TouchPhase::Up => ReadingAction::Release(PointerButton::PRIMARY),
            TouchPhase::Cancel => ReadingAction::Cancel(NativeCancel::Platform),
        };
        let read = |sample: &UITouch, action| read_with_buttons(sample, action, None);
        let reading = read(touch, action);
        // A move carries the samples UIKit coalesced into it (a Pencil
        // reports at 240 Hz, the display takes fewer) and the ones it
        // predicts. The coalesced list ends with the touch itself.
        if let (TouchPhase::Move, Some(event)) = (phase, event) {
            let coalesced = event
                .coalescedTouchesForTouch(touch)
                .map_or_default(|samples| samples.to_vec());
            let predicted = event
                .predictedTouchesForTouch(touch)
                .map_or_default(|samples| samples.to_vec());
            return crate::input::apple::samples::assemble_move(
                &mut self.contacts,
                &mut self.batch,
                &reading,
                coalesced
                    .iter()
                    .map(|sample| read(sample, ReadingAction::Move)),
                predicted
                    .iter()
                    .map(|sample| read(sample, ReadingAction::Move)),
            )
            .into_vec();
        }
        self.assemble(&reading)
    }

    fn assemble(&mut self, reading: &NativeReading) -> Vec<PlatformInput> {
        decode(&mut self.contacts, reading)
            .unwrap_or_else(DecodeError::into_inputs)
            .into_vec()
    }
}

/// The modifiers held as UIKit made an event, from its `modifierFlags`.
fn modifiers_of_flags(flags: UIKeyModifierFlags) -> Modifiers {
    crate::input::apple::keys::modifiers_of_flags(flags.0.cast_unsigned())
}

/// One UIKit sample of `contact` as a reading: its location in `view`,
/// its force where `has_force`, its radius and a Pencil's angles, on its
/// hardware uptime.
fn touch_reading(
    touch: &UITouch,
    contact: NativeContact,
    kind: PointerKind,
    action: ReadingAction,
    view: Option<&UIView>,
    has_force: bool,
) -> NativeReading {
    let location = touch.locationInView(view);
    let mut sensors = touch_sensors(
        has_force,
        touch.force(),
        touch.maximumPossibleForce(),
        touch.majorRadius(),
    );
    if matches!(kind, PointerKind::Pen { .. }) {
        sensors.angles = pen_angles(touch.altitudeAngle(), touch.azimuthAngleInView(view));
        if touch.respondsToSelector(sel!(rollAngle)) {
            // SAFETY: `rollAngle` returns `CGFloat` in radians (iOS 17.5+).
            let roll: f64 = unsafe { msg_send![touch, rollAngle] };
            sensors.twist_degrees = Some(roll.to_degrees());
        }
    }
    let sensors = sensors.normalize_driver_readings();
    let reading = NativeReading::new(
        contact,
        kind,
        action,
        ReadingTime::coarse(NativeTime::UptimeSeconds(touch.timestamp())),
    )
    .at_logical(location.x, location.y)
    .with_sensors(sensors);
    if contact == PENCIL || contact == CURSOR {
        reading.with_primary(true)
    } else {
        reading
    }
}

fn pointer_kind(touch: &UITouch) -> PointerKind {
    let kind = touch.r#type();
    if kind == UITouchType::Stylus {
        PointerKind::Pen { tool: PenTool::Tip }
    } else if kind == UITouchType::IndirectPointer {
        PointerKind::Mouse
    } else {
        PointerKind::Touch
    }
}

/// Pencil angles, kept only when UIKit reports a valid pair.
fn pen_angles(altitude: f64, azimuth: f64) -> Option<PenAngles> {
    PenOrientation::try_new(altitude, azimuth)
        .is_ok()
        .then_some(PenAngles::Spherical {
            altitude: Some(altitude),
            azimuth: Some(azimuth),
        })
}

/// A touch's force, normalized by its maximum when the environment reports
/// force, and its contact diameter in points when UIKit measures a radius.
fn touch_sensors(has_force: bool, force: f64, maximum_force: f64, radius: f64) -> RawSensors {
    let normalized_force = force / maximum_force;
    RawSensors {
        pressure: (has_force
            && maximum_force.is_finite()
            && maximum_force > 0.0
            && (0.0..=1.0).contains(&normalized_force))
        .then_some(normalized_force),
        contact_size: (radius > 0.0 && radius.is_finite()).then_some((radius * 2.0, radius * 2.0)),
        ..RawSensors::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_platform::input::pointer::{PointerEvent, Pressure};

    /// The Down a Pencil-less touch with `sensors` assembles into.
    fn down(sensors: RawSensors) -> flui_platform::input::pointer::PointerSample {
        let mut contacts = ContactRegistry::new(NativeClock::epoch_only());
        let reading = NativeReading::new(
            NativeContact(9),
            PointerKind::Touch,
            ReadingAction::Press(PointerButton::PRIMARY),
            ReadingTime::epoch(EventTime::from_nanos(10)),
        )
        .at_logical(1.25, 2.5)
        .with_sensors(sensors);
        decode(&mut contacts, &reading)
            .expect("valid touch")
            .iter()
            .find_map(|input| match input.as_pointer() {
                Some(PointerEvent::Down(press)) => Some(press.sample),
                _ => None,
            })
            .expect("down")
    }

    #[test]
    fn native_touch_readings_keep_sensor_presence_and_pen_angles() {
        for (has_force, force, maximum, expected) in [
            (false, 1.0, 1.0, None),
            (true, 0.0, 4.0, Some(0.0)),
            (true, 2.0, 4.0, Some(0.5)),
            (true, 2.0, 0.0, None),
            (true, f64::INFINITY, 4.0, None),
        ] {
            let sample = down(touch_sensors(has_force, force, maximum, 3.25));
            assert_eq!(sample.pressure.map(Pressure::get), expected);
            let extent = sample.contact_size.expect("reported radius");
            assert_eq!((extent.get().width, extent.get().height), (6.5, 6.5));
            assert_eq!(sample.orientation, None);
            assert_eq!(sample.tangential_pressure, None);
            assert_eq!(sample.twist, None);
        }
        let pen = down(RawSensors {
            angles: pen_angles(std::f64::consts::FRAC_PI_4, std::f64::consts::FRAC_PI_2),
            ..touch_sensors(true, 1.0, 4.0, 0.0)
        });
        let orientation = pen.orientation.expect("reported Pencil angles");
        assert_eq!(orientation.altitude(), Some(std::f64::consts::FRAC_PI_4));
        assert_eq!(orientation.azimuth(), Some(std::f64::consts::FRAC_PI_2));
        assert_eq!(pen.contact_size, None);
        assert_eq!(pen_angles(f64::NAN, 0.0), None);
    }

    /// A scroll, a pinch or the cursor's move with Shift held says so.
    #[test]
    fn an_indirect_gesture_carries_the_modifiers_held() {
        const CHANGED: isize = UIGestureRecognizerState::Changed.0;
        const BEGAN: isize = UIGestureRecognizerState::Began.0;
        for (name, gesture) in [
            ("hover", TrackpadGesture::Hover),
            (
                "scroll",
                TrackpadGesture::Scroll {
                    translation: (0.0, 8.0),
                },
            ),
            (
                "wheel",
                TrackpadGesture::Wheel {
                    translation: (0.0, 8.0),
                },
            ),
            ("pinch", TrackpadGesture::Pinch { scale: 1.5 }),
        ] {
            let mut state = TouchInputState::default();
            let events: Vec<PlatformInput> = [BEGAN, CHANGED]
                .into_iter()
                .flat_map(|step| state.trackpad(gesture, step, (4.0, 4.0), None, Modifiers::SHIFT))
                .collect();
            let carried: Vec<Modifiers> = events
                .iter()
                .filter_map(|input| match input.as_pointer()? {
                    PointerEvent::Move(event) => Some(event.modifiers),
                    PointerEvent::Scroll(event) => Some(event.modifiers),
                    PointerEvent::PanZoom(event) => Some(event.modifiers),
                    _ => None,
                })
                .collect();
            assert!(!carried.is_empty(), "{name}: {events:?}");
            assert!(
                carried.iter().all(|held| *held == Modifiers::SHIFT),
                "{name}: {carried:?}"
            );
        }
    }
}
