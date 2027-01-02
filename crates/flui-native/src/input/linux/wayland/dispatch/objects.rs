//! The dispatch of the input's objects on the owner's queue: each records what the
//! compositor said, and runs no handler.

use cursor_icon::CursorIcon;
use flui_platform::Cursor;
use flui_platform::input::pointer::{PenTool, PointerKind};
use wayland_client::protocol::wl_keyboard::{self, KeymapFormat, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    self, WpCursorShapeDeviceV1,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::{
    self, WpCursorShapeManagerV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_hold_v1::{
    self, ZwpPointerGestureHoldV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_pinch_v1::{
    self, ZwpPointerGesturePinchV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_swipe_v1::{
    self, ZwpPointerGestureSwipeV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::{
    self, ZwpPointerGesturesV1,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_manager_v2::{self, ZwpTabletManagerV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_group_v2::{
    self, ZwpTabletPadGroupV2,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_ring_v2::{
    self, ZwpTabletPadRingV2,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_strip_v2::{
    self, ZwpTabletPadStripV2,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_v2::{self, ZwpTabletPadV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_seat_v2::{self, ZwpTabletSeatV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_tool_v2::{
    self, ButtonState, Type as ToolType, ZwpTabletToolV2,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_v2::{self, ZwpTabletV2};

use super::super::wire::{
    Axis, AxisSource, HoldWire, PinchWire, PointerWire, SeatEvent, SeatKey, SwipeWire, ToolWire,
    TouchWire,
};
use super::cursors::show_cursor;
use super::grab::let_go_on_leave;
use super::popups::PointedSurface;
use super::{
    MAX_TABLETS, MAX_TOOLS, POINTER_FRAMES, PointerObjects, Shared, Wire, arrival, frame_event,
    gesture_objects, release_keyboard, release_pointer, shared_of, surface_key,
};
use crate::input::assembly::NativeDevice;
use crate::input::keys::repeat::RepeatSettings;
use crate::owner::linux::wayland::WaylandState;

/// A seat's (and its tablet seat's) user data.
pub(crate) struct SeatData {
    pub(super) seat: SeatKey,
}

/// A pointer's user data.
pub(crate) struct PointerData {
    pub(super) device: NativeDevice,
    pub(super) seat: SeatKey,
}

/// A keyboard's user data.
pub(crate) struct KeyboardData {
    pub(super) seat: SeatKey,
}

/// A touchscreen's user data.
pub(crate) struct TouchData {
    pub(super) device: NativeDevice,
    pub(super) seat: SeatKey,
}

/// A touchpad gesture object's user data: the device its gestures are, and
/// the pointer they belong to.
pub(crate) struct GestureData {
    pub(super) device: NativeDevice,
    pub(super) pointer: NativeDevice,
}

/// A tablet tool its seat keeps: its device label and the kind its `type`
/// event named.
pub(super) struct HeldTool {
    pub(super) tool: ZwpTabletToolV2,
    pub(super) device: NativeDevice,
    pub(super) kind: Option<PointerKind>,
}

impl Shared {
    /// The device label and seat of `tool`, with the kind its `type` event
    /// named; `None` for a tool no seat keeps, whose events are dropped.
    fn tool(&self, tool: &ZwpTabletToolV2) -> Option<(NativeDevice, SeatKey, PointerKind)> {
        self.objects.borrow().seats.iter().find_map(|seat| {
            let held = seat.tools.iter().find(|held| held.tool == *tool)?;
            let kind = held.kind.unwrap_or(PointerKind::Pen { tool: PenTool::Tip });
            Some((held.device, seat.key, kind))
        })
    }

    /// `tool`'s `type` event named `kind`.
    fn set_tool_kind(&self, tool: &ZwpTabletToolV2, kind: PointerKind) {
        let mut objects = self.objects.borrow_mut();
        if let Some(held) = objects
            .seats
            .iter_mut()
            .flat_map(|seat| seat.tools.iter_mut())
            .find(|held| held.tool == *tool)
        {
            held.kind = Some(kind);
        }
    }
}

impl Dispatch<WlSeat, SeatData> for WaylandState {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        data: &SeatData,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities { capabilities } = event else {
            return;
        };
        let Some(shared) = shared_of(state) else {
            return;
        };
        let capabilities = match capabilities {
            WEnum::Value(capabilities) => capabilities,
            WEnum::Unknown(bits) => Capability::from_bits_truncate(bits),
        };
        let time = arrival(None);
        let key = data.seat;
        let mut gone_pointer = None;
        let mut gone_keyboard = None;
        let mut gone_touch = None;
        {
            let mut objects = shared.objects.borrow_mut();
            let gestures = objects
                .gestures
                .as_ref()
                .map(|(_, manager)| manager.clone());
            let shapes = objects.shapes.as_ref().map(|(_, manager)| manager.clone());
            if let Some(held) = objects.seats.iter_mut().find(|held| held.key == key) {
                if capabilities.contains(Capability::Pointer) {
                    // A pointer past the last device label is not made.
                    if held.pointer.is_none()
                        && let Some(device) = shared.label()
                    {
                        let pointer = seat.get_pointer(queue, PointerData { device, seat: key });
                        let mut pointer_objects = PointerObjects {
                            shape: shapes
                                .as_ref()
                                .map(|manager| manager.get_pointer(&pointer, queue, ())),
                            pointer,
                            device,
                            gestures: None,
                            cursor_surface: None,
                            focus: None,
                            focus_surface: None,
                            frame_focus: None,
                            locked: false,
                        };
                        pointer_objects.gestures = gestures.as_ref().and_then(|manager| {
                            gesture_objects(manager, &pointer_objects, queue, shared)
                        });
                        held.pointer = Some(pointer_objects);
                        shared.record_seat(
                            time,
                            SeatEvent::DeviceAdded {
                                device,
                                kind: PointerKind::Mouse,
                                seat: key,
                            },
                        );
                    }
                } else {
                    gone_pointer = held.pointer.take();
                }
                if capabilities.contains(Capability::Keyboard) {
                    if held.keyboard.is_none() {
                        held.keyboard = Some(seat.get_keyboard(queue, KeyboardData { seat: key }));
                    }
                } else {
                    gone_keyboard = held.keyboard.take();
                }
                if capabilities.contains(Capability::Touch) {
                    if held.touch.is_none()
                        && let Some(device) = shared.label()
                    {
                        held.touch = Some((
                            seat.get_touch(queue, TouchData { device, seat: key }),
                            device,
                        ));
                        shared.record_seat(
                            time,
                            SeatEvent::DeviceAdded {
                                device,
                                kind: PointerKind::Touch,
                                seat: key,
                            },
                        );
                    }
                } else {
                    gone_touch = held.touch.take();
                }
            }
        }
        // The seat itself stays: only the devices it lost go.
        if let Some(pointer) = gone_pointer {
            release_pointer(pointer, seat, shared, time);
        }
        if let Some(keyboard) = gone_keyboard {
            release_keyboard(&keyboard, key, shared);
        }
        if let Some((touch, device)) = gone_touch {
            if touch.version() >= 3 {
                touch.release();
            }
            shared.record_seat(time, SeatEvent::DeviceRemoved { device });
        }
    }
}

impl Dispatch<WlPointer, PointerData> for WaylandState {
    fn event(
        state: &mut Self,
        pointer: &WlPointer,
        event: wl_pointer::Event,
        data: &PointerData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(state) else {
            return;
        };
        // Over a window's own frame the pointer is the frame's.
        if frame_event(shared, pointer, data, &event) {
            return;
        }
        let axis = |axis: WEnum<wl_pointer::Axis>| match axis {
            WEnum::Value(wl_pointer::Axis::HorizontalScroll) => Some(Axis::Horizontal),
            WEnum::Value(wl_pointer::Axis::VerticalScroll) => Some(Axis::Vertical),
            _ => None,
        };
        let (time, wire) = match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                let Some(PointedSurface {
                    surface: key,
                    window: shown_by,
                }) = shared.pointed_surface(&surface)
                else {
                    return;
                };
                let (cursor, scale) = shared
                    .windows
                    .borrow()
                    .iter()
                    .find(|window| surface_key(window.id) == shown_by)
                    .map_or((Cursor::Icon(CursorIcon::Default), 1.0), |window| {
                        (window.cursor.clone(), (window.scale)())
                    });
                {
                    let mut objects = shared.objects.borrow_mut();
                    for held in objects
                        .seats
                        .iter_mut()
                        .filter_map(|seat| seat.pointer.as_mut())
                    {
                        if held.pointer == *pointer {
                            held.focus = Some((shown_by, serial));
                            held.focus_surface = Some(surface.clone());
                        }
                    }
                    show_cursor(shared, &mut objects, shown_by, &cursor, scale);
                }
                if let Some((frame, seat)) = shared.content_frame(pointer) {
                    frame.content_moved(&seat, surface_x, surface_y);
                }
                (
                    arrival(None),
                    PointerWire::Enter {
                        surface: key,
                        x: surface_x,
                        y: surface_y,
                    },
                )
            }
            wl_pointer::Event::Leave { .. } => {
                {
                    let mut objects = shared.objects.borrow_mut();
                    if let Some(held) = objects
                        .seats
                        .iter_mut()
                        .filter_map(|seat| seat.pointer.as_mut())
                        .find(|held| held.pointer == *pointer)
                    {
                        held.focus = None;
                        held.focus_surface = None;
                    }
                }
                shared.record_leave(data.seat);
                (arrival(None), PointerWire::Leave)
            }
            wl_pointer::Event::Motion {
                time,
                surface_x,
                surface_y,
            } => {
                // A pointer held in place moves by its relative motion alone.
                if shared.is_locked(pointer) {
                    return;
                }
                if let Some((frame, seat)) = shared.content_frame(pointer) {
                    frame.content_moved(&seat, surface_x, surface_y);
                }
                (
                    arrival(Some(time)),
                    PointerWire::Motion {
                        x: surface_x,
                        y: surface_y,
                    },
                )
            }
            wl_pointer::Event::Button {
                serial,
                time,
                button,
                state: button_state,
            } => {
                let pressed = button_state == WEnum::Value(wl_pointer::ButtonState::Pressed);
                if pressed {
                    let surface = shared
                        .objects
                        .borrow()
                        .seats
                        .iter()
                        .filter_map(|seat| seat.pointer.as_ref())
                        .find(|held| held.pointer == *pointer)
                        .and_then(|held| held.focus_surface.clone());
                    if let Some(surface) = surface {
                        shared.record_input(data.seat, serial, surface.clone());
                        shared.record_button(data.seat, Some((serial, surface)));
                    }
                } else {
                    shared.record_button(data.seat, None);
                }
                // A press on a title bar of the application's, and the
                // release of one, is the window's, not its input's.
                if let Some((frame, seat)) = shared.content_frame(pointer)
                    && frame.content_button(&seat, serial, button, pressed)
                {
                    return;
                }
                (
                    arrival(Some(time)),
                    PointerWire::Button {
                        serial,
                        code: button,
                        pressed,
                    },
                )
            }
            wl_pointer::Event::Axis {
                time,
                axis: which,
                value,
            } => {
                let Some(which) = axis(which) else {
                    return;
                };
                (
                    arrival(Some(time)),
                    PointerWire::Axis { axis: which, value },
                )
            }
            wl_pointer::Event::Frame => (arrival(None), PointerWire::Frame),
            wl_pointer::Event::AxisSource { axis_source } => {
                let source = match axis_source {
                    WEnum::Value(wl_pointer::AxisSource::Wheel) => AxisSource::Wheel,
                    WEnum::Value(wl_pointer::AxisSource::Finger) => AxisSource::Finger,
                    WEnum::Value(wl_pointer::AxisSource::Continuous) => AxisSource::Continuous,
                    WEnum::Value(wl_pointer::AxisSource::WheelTilt) => AxisSource::WheelTilt,
                    _ => return,
                };
                (arrival(None), PointerWire::AxisSource(source))
            }
            wl_pointer::Event::AxisStop { time, axis: which } => {
                let Some(which) = axis(which) else {
                    return;
                };
                (arrival(Some(time)), PointerWire::AxisStop(which))
            }
            wl_pointer::Event::AxisDiscrete {
                axis: which,
                discrete,
            } => {
                let Some(which) = axis(which) else {
                    return;
                };
                (
                    arrival(None),
                    PointerWire::AxisDiscrete {
                        axis: which,
                        discrete,
                    },
                )
            }
            wl_pointer::Event::AxisValue120 {
                axis: which,
                value120,
            } => {
                let Some(which) = axis(which) else {
                    return;
                };
                (
                    arrival(None),
                    PointerWire::AxisValue120 {
                        axis: which,
                        value120,
                    },
                )
            }
            wl_pointer::Event::AxisRelativeDirection {
                axis: which,
                direction,
            } => {
                let Some(which) = axis(which) else {
                    return;
                };
                let inverted = match direction {
                    WEnum::Value(wl_pointer::AxisRelativeDirection::Inverted) => true,
                    WEnum::Value(wl_pointer::AxisRelativeDirection::Identical) => false,
                    _ => return,
                };
                (
                    arrival(None),
                    PointerWire::AxisRelativeDirection {
                        axis: which,
                        inverted,
                    },
                )
            }
            _ => return,
        };
        let framed = pointer.version() >= POINTER_FRAMES;
        shared.record_seat(
            time,
            SeatEvent::Pointer {
                device: data.device,
                event: wire,
            },
        );
        // Before frames, each event stands alone.
        if !framed && wire != PointerWire::Frame {
            shared.record_seat(
                time,
                SeatEvent::Pointer {
                    device: data.device,
                    event: PointerWire::Frame,
                },
            );
        }
    }
}

impl Dispatch<WlKeyboard, KeyboardData> for WaylandState {
    fn event(
        wayland: &mut Self,
        keyboard: &WlKeyboard,
        event: wl_keyboard::Event,
        data: &KeyboardData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(wayland) else {
            return;
        };
        let seat = data.seat;
        let wire = match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                if format != WEnum::Value(KeymapFormat::XkbV1) {
                    tracing::warn!("the compositor's keymap is not XKB's: keys are unread");
                    return;
                }
                Wire::Keymap {
                    seat,
                    fd,
                    size,
                    version: keyboard.version(),
                }
            }
            wl_keyboard::Event::Enter {
                serial, surface, ..
            } => {
                // A popup that grabs has the keyboard for its window: the keys stay the window's.
                let surface = shared.window_surface(&surface).unwrap_or(surface);
                let focus = shared.surface_of(&surface);
                let entered = focus.map(|_| surface);
                shared.set_keyboard_focus(seat, entered.clone());
                // The keyboard entering a window is input a token may name.
                if let Some(surface) = entered {
                    shared.record_input(seat, serial, surface);
                }
                Wire::KeyFocus { seat, focus }
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                let surface = shared.window_surface(&surface).unwrap_or(surface);
                shared.set_keyboard_focus(seat, None);
                // A window holds the pointer only while it has the keyboard.
                let_go_on_leave(shared, seat, &surface);
                // The clipboard sets no selection under an input the window
                // took once the keyboard left it.
                shared.record_keyboard_leave(seat, &surface);
                Wire::KeyFocus { seat, focus: None }
            }
            wl_keyboard::Event::Key {
                serial,
                time,
                key,
                state,
            } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                if pressed && let Some(surface) = shared.keyboard_focus(seat) {
                    shared.record_input(seat, serial, surface);
                }
                Wire::Key {
                    seat,
                    serial,
                    time: arrival(Some(time)),
                    code: key,
                    pressed,
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => Wire::Modifiers {
                seat,
                depressed: mods_depressed,
                latched: mods_latched,
                locked: mods_locked,
                group,
                time: arrival(None),
            },
            wl_keyboard::Event::RepeatInfo { rate, delay } => Wire::RepeatInfo {
                seat,
                settings: RepeatSettings::told(rate, delay),
            },
            _ => return,
        };
        shared.record(wire);
    }
}

impl Dispatch<WlTouch, TouchData> for WaylandState {
    fn event(
        state: &mut Self,
        _: &WlTouch,
        event: wl_touch::Event,
        data: &TouchData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(state) else {
            return;
        };
        let (time, wire) = match event {
            wl_touch::Event::Down {
                serial,
                time,
                surface,
                id,
                x,
                y,
            } => {
                let Some(PointedSurface { surface: key, .. }) = shared.pointed_surface(&surface)
                else {
                    return;
                };
                shared.record_input(data.seat, serial, surface);
                (
                    arrival(Some(time)),
                    TouchWire::Down {
                        serial,
                        surface: key,
                        id,
                        x,
                        y,
                    },
                )
            }
            wl_touch::Event::Up { time, id, .. } => (arrival(Some(time)), TouchWire::Up { id }),
            wl_touch::Event::Motion { time, id, x, y } => {
                (arrival(Some(time)), TouchWire::Motion { id, x, y })
            }
            wl_touch::Event::Shape { id, major, minor } => {
                (arrival(None), TouchWire::Shape { id, major, minor })
            }
            wl_touch::Event::Frame => (arrival(None), TouchWire::Frame),
            wl_touch::Event::Cancel => (arrival(None), TouchWire::Cancel),
            _ => return,
        };
        shared.record_seat(
            time,
            SeatEvent::Touch {
                device: data.device,
                event: wire,
            },
        );
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, GestureData> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        data: &GestureData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(state) else {
            return;
        };
        let (time, wire) = match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin { time, surface, .. } => {
                let Some(PointedSurface { surface, .. }) = shared.pointed_surface(&surface) else {
                    return;
                };
                (arrival(Some(time)), PinchWire::Begin { surface })
            }
            zwp_pointer_gesture_pinch_v1::Event::Update {
                time,
                dx,
                dy,
                scale,
                rotation,
            } => (
                arrival(Some(time)),
                PinchWire::Update {
                    dx,
                    dy,
                    scale,
                    rotation,
                },
            ),
            zwp_pointer_gesture_pinch_v1::Event::End {
                time, cancelled, ..
            } => (
                arrival(Some(time)),
                PinchWire::End {
                    cancelled: cancelled != 0,
                },
            ),
            _ => return,
        };
        shared.record_seat(
            time,
            SeatEvent::Pinch {
                device: data.device,
                pointer: data.pointer,
                event: wire,
            },
        );
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, GestureData> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGestureSwipeV1,
        event: zwp_pointer_gesture_swipe_v1::Event,
        data: &GestureData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(state) else {
            return;
        };
        let (time, wire) = match event {
            zwp_pointer_gesture_swipe_v1::Event::Begin {
                time,
                surface,
                fingers,
                ..
            } => {
                let Some(PointedSurface { surface, .. }) = shared.pointed_surface(&surface) else {
                    return;
                };
                (arrival(Some(time)), SwipeWire::Begin { surface, fingers })
            }
            zwp_pointer_gesture_swipe_v1::Event::Update { time, dx, dy } => {
                (arrival(Some(time)), SwipeWire::Update { dx, dy })
            }
            zwp_pointer_gesture_swipe_v1::Event::End {
                time, cancelled, ..
            } => (
                arrival(Some(time)),
                SwipeWire::End {
                    cancelled: cancelled != 0,
                },
            ),
            _ => return,
        };
        shared.record_seat(
            time,
            SeatEvent::Swipe {
                device: data.device,
                pointer: data.pointer,
                event: wire,
            },
        );
    }
}

impl Dispatch<ZwpPointerGestureHoldV1, GestureData> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGestureHoldV1,
        event: zwp_pointer_gesture_hold_v1::Event,
        data: &GestureData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(state) else {
            return;
        };
        let (time, wire) = match event {
            zwp_pointer_gesture_hold_v1::Event::Begin { time, surface, .. } => {
                let Some(PointedSurface { surface, .. }) = shared.pointed_surface(&surface) else {
                    return;
                };
                (arrival(Some(time)), HoldWire::Begin { surface })
            }
            zwp_pointer_gesture_hold_v1::Event::End {
                time, cancelled, ..
            } => (
                arrival(Some(time)),
                HoldWire::End {
                    cancelled: cancelled != 0,
                },
            ),
            _ => return,
        };
        shared.record_seat(
            time,
            SeatEvent::Hold {
                device: data.device,
                pointer: data.pointer,
                event: wire,
            },
        );
    }
}

impl Dispatch<ZwpTabletSeatV2, SeatData> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ZwpTabletSeatV2,
        event: zwp_tablet_seat_v2::Event,
        data: &SeatData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // FLUI reads neither a tablet (its tools carry the input) nor a pad
        // (its buttons, rings and strips stay the compositor's shortcuts). A
        // pad goes as it comes; a tablet is held, bounded, until removed,
        // since its tools come into proximity only while it is.
        match &event {
            zwp_tablet_seat_v2::Event::TabletAdded { id } => {
                let held = shared_of(state).is_some_and(|shared| {
                    let mut objects = shared.objects.borrow_mut();
                    let Some(seat) = objects.seats.iter_mut().find(|seat| seat.key == data.seat)
                    else {
                        return false;
                    };
                    if seat.tablets.len() < MAX_TABLETS {
                        seat.tablets.push(id.clone());
                        true
                    } else {
                        tracing::debug!(
                            "a Wayland tablet past {MAX_TABLETS} on its seat was refused"
                        );
                        false
                    }
                });
                if !held {
                    id.destroy();
                }
                return;
            }
            zwp_tablet_seat_v2::Event::PadAdded { id } => {
                id.destroy();
                return;
            }
            _ => {}
        }
        if let zwp_tablet_seat_v2::Event::ToolAdded { id } = event
            && let Some(shared) = shared_of(state)
        {
            // A tool past the last device label has none to carry.
            let Some(device) = shared.label() else {
                tracing::debug!("a Wayland tablet tool past the last device label was refused");
                id.destroy();
                return;
            };
            // The seat keeps its tools, which go with it.
            let kept = {
                let mut objects = shared.objects.borrow_mut();
                objects
                    .seats
                    .iter_mut()
                    .find(|seat| seat.key == data.seat)
                    .and_then(|seat| {
                        (seat.tools.len() < MAX_TOOLS).then(|| {
                            seat.tools.push(HeldTool {
                                tool: id.clone(),
                                device,
                                kind: None,
                            });
                        })
                    })
            };
            if kept.is_none() {
                // A tool it does not keep has no device: its events are
                // dropped until it goes.
                tracing::debug!("a Wayland tablet tool past {MAX_TOOLS} on its seat was refused");
                id.destroy();
            }
        }
    }

    event_created_child!(WaylandState, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

/// The pointer kind a tablet tool of `kind` is.
fn tool_kind(kind: ToolType) -> PointerKind {
    match kind {
        ToolType::Eraser => PointerKind::Pen {
            tool: PenTool::Eraser,
        },
        ToolType::Mouse | ToolType::Lens => PointerKind::Mouse,
        _ => PointerKind::Pen { tool: PenTool::Tip },
    }
}

impl Dispatch<ZwpTabletToolV2, ()> for WaylandState {
    fn event(
        wayland: &mut Self,
        tool: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(shared) = shared_of(wayland) else {
            return;
        };
        let Some((device, seat, kind)) = shared.tool(tool) else {
            return;
        };
        let wire = match event {
            zwp_tablet_tool_v2::Event::Type { tool_type } => {
                if let WEnum::Value(tool_type) = tool_type {
                    shared.set_tool_kind(tool, tool_kind(tool_type));
                }
                return;
            }
            zwp_tablet_tool_v2::Event::Done => {
                shared.record_seat(arrival(None), SeatEvent::DeviceAdded { device, kind, seat });
                return;
            }
            zwp_tablet_tool_v2::Event::Removed => {
                for held in &mut shared.objects.borrow_mut().seats {
                    held.tools.retain(|held| held.tool != *tool);
                }
                shared.record_seat(arrival(None), SeatEvent::DeviceRemoved { device });
                tool.destroy();
                return;
            }
            zwp_tablet_tool_v2::Event::ProximityIn { surface, .. } => {
                let Some(PointedSurface { surface, .. }) = shared.pointed_surface(&surface) else {
                    return;
                };
                ToolWire::ProximityIn { surface }
            }
            zwp_tablet_tool_v2::Event::ProximityOut => ToolWire::ProximityOut,
            zwp_tablet_tool_v2::Event::Down { serial } => ToolWire::Down { serial },
            zwp_tablet_tool_v2::Event::Up => ToolWire::Up,
            zwp_tablet_tool_v2::Event::Motion { x, y } => ToolWire::Motion { x, y },
            zwp_tablet_tool_v2::Event::Pressure { pressure } => ToolWire::Pressure(pressure),
            zwp_tablet_tool_v2::Event::Distance { distance } => ToolWire::Distance(distance),
            zwp_tablet_tool_v2::Event::Tilt { tilt_x, tilt_y } => ToolWire::Tilt {
                x: tilt_x,
                y: tilt_y,
            },
            zwp_tablet_tool_v2::Event::Rotation { degrees } => ToolWire::Rotation(degrees),
            zwp_tablet_tool_v2::Event::Slider { position } => ToolWire::Slider(position),
            zwp_tablet_tool_v2::Event::Button { button, state, .. } => ToolWire::Button {
                code: button,
                pressed: state == WEnum::Value(ButtonState::Pressed),
            },
            zwp_tablet_tool_v2::Event::Frame { time } => {
                shared.record_seat(
                    arrival(Some(time)),
                    SeatEvent::Tool {
                        device,
                        kind,
                        event: ToolWire::Frame,
                    },
                );
                return;
            }
            _ => return,
        };
        // A tool's events carry no time: its frame does.
        shared.record_seat(
            arrival(None),
            SeatEvent::Tool {
                device,
                kind,
                event: wire,
            },
        );
    }
}

impl Dispatch<ZwpTabletV2, ()> for WaylandState {
    fn event(
        state: &mut Self,
        tablet: &ZwpTabletV2,
        event: zwp_tablet_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Its name, ids and path say nothing FLUI reads; it goes when the
        // compositor removes it, or with its seat.
        if !matches!(event, zwp_tablet_v2::Event::Removed) {
            return;
        }
        if let Some(shared) = shared_of(state) {
            for seat in &mut shared.objects.borrow_mut().seats {
                seat.tablets.retain(|held| held != tablet);
            }
        }
        tablet.destroy();
    }
}

// A pad is destroyed as it is added; a group, ring or strip the compositor
// made for it before that goes the moment any event of its own, or of its
// parent, reaches it.
impl Dispatch<ZwpTabletPadV2, ()> for WaylandState {
    fn event(
        _: &mut Self,
        pad: &ZwpTabletPadV2,
        event: zwp_tablet_pad_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_pad_v2::Event::Group { pad_group } = event {
            pad_group.destroy();
        }
        pad.destroy();
    }

    event_created_child!(WaylandState, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for WaylandState {
    fn event(
        _: &mut Self,
        group: &ZwpTabletPadGroupV2,
        event: zwp_tablet_pad_group_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_tablet_pad_group_v2::Event::Ring { ring } => ring.destroy(),
            zwp_tablet_pad_group_v2::Event::Strip { strip } => strip.destroy(),
            _ => {}
        }
        group.destroy();
    }

    event_created_child!(WaylandState, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadRingV2, ()> for WaylandState {
    fn event(
        _: &mut Self,
        ring: &ZwpTabletPadRingV2,
        _: zwp_tablet_pad_ring_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        ring.destroy();
    }
}

impl Dispatch<ZwpTabletPadStripV2, ()> for WaylandState {
    fn event(
        _: &mut Self,
        strip: &ZwpTabletPadStripV2,
        _: zwp_tablet_pad_strip_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        strip.destroy();
    }
}

impl Dispatch<ZwpTabletManagerV2, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ZwpTabletManagerV2,
        _: zwp_tablet_manager_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

impl Dispatch<ZwpPointerGesturesV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ZwpPointerGesturesV1,
        _: zwp_pointer_gestures_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

impl Dispatch<WpCursorShapeManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WpCursorShapeManagerV1,
        _: wp_cursor_shape_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

impl Dispatch<WpCursorShapeDeviceV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WpCursorShapeDeviceV1,
        _: wp_cursor_shape_device_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A cursor shape device has no events.
    }
}
