//! The live input on the X server `DISPLAY` names; each case is skipped
//! where none answers.

use flui_foundation::testing::capability::Capability;
use std::cell::Cell;
use std::rc::{Rc, Weak};

use cursor_icon::CursorIcon;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::DispatchEventResult;
use flui_platform::input::capabilities::InputCapabilities;
use flui_platform::{
    CloseDecision, Cursor, FrameRequest, FrameRequestOutcome, PlatformInput, SurfaceChange,
    WindowHandler, WindowId,
};

use super::X11Input;
use crate::owner::linux::x11::{
    InputTarget, KeysAsTyped, LoopInput, WindowRef, WindowScale, X11Connection,
};
use crate::owner::window_delivery::WindowDelivery;

/// A handler whose drop sets a window's cursor through the input, as a
/// renderer or a view that resets the cursor as it goes may.
struct ResetsTheCursor {
    input: Weak<X11Input>,
    window: WindowRef,
    dropped: Rc<Cell<bool>>,
}

impl WindowHandler for ResetsTheCursor {
    fn input(&self, _event: PlatformInput) -> DispatchEventResult {
        DispatchEventResult::default()
    }

    fn state_changed(&self) {}

    fn frame_requested(&self, _request: FrameRequest) -> FrameRequestOutcome {
        FrameRequestOutcome::Declined
    }

    fn close_requested(&self) -> CloseDecision {
        CloseDecision::Close
    }

    fn closed(&self) {}

    fn surface_changed(&self, _change: SurfaceChange) {}

    fn back_requested(&self) {}
    fn location_requested(&self, _: String) {}
    fn back_gesture(&self, _: flui_platform::BackGestureEvent) {}

    fn native_view(
        &self,
        _: flui_foundation::NativeViewId,
        _: flui_platform::native_view::NativeViewEvent,
    ) {
    }
    fn menu_bar(&self, _: flui_platform::menu::MenuBarEvent) {}
    fn is_menu_entry_enabled(&self, _: flui_platform::menu::MenuEntryId) -> bool {
        false
    }
    fn lift(
        &self,
        _: flui_foundation::PressId,
    ) -> Option<flui_platform::transfer::drag::OsDragRequest> {
        None
    }

    fn popup_input(
        &self,
        _: flui_foundation::PopupId,
        _: flui_platform::PlatformInput,
    ) -> flui_platform::DispatchEventResult {
        flui_platform::DispatchEventResult::default()
    }
    fn popup(&self, _: flui_foundation::PopupId, _: flui_platform::popup::PopupEvent) {}
    fn popup_surface_changed(
        &self,
        _: flui_foundation::PopupId,
        _: flui_platform::popup::PopupSurfaceChange,
    ) {
    }
}

impl Drop for ResetsTheCursor {
    fn drop(&mut self) {
        if let Some(input) = self.input.upgrade() {
            // Refused or not, it must not find the input borrowed.
            drop(input.set_cursor(self.window, &Cursor::Icon(CursorIcon::Default)));
        }
        self.dropped.set(true);
    }
}

fn target(input: &Rc<X11Input>, window: WindowRef, dropped: &Rc<Cell<bool>>) -> InputTarget {
    let handler = Rc::new(ResetsTheCursor {
        input: Rc::downgrade(input),
        window,
        dropped: Rc::clone(dropped),
    });
    InputTarget {
        window,
        delivery: Rc::new(WindowDelivery::new(handler, InputCapabilities::UNAVAILABLE)),
        scale: WindowScale::new(flui_foundation::geometry::DevicePixelRatio::ONE),
    }
}

/// A window's entry its X id's next window replaces goes with no borrow of
/// the input held: the handler it lets go of may set a cursor as it drops.
#[test]
fn a_handler_dropped_with_its_entry_may_set_a_cursor() {
    let Some(connection) = Capability::X11.offered(X11Connection::connect().ok()) else {
        return;
    };
    let input = X11Input::new(&connection, Rc::new(KeysAsTyped));
    let xid = connection.root();
    let dropped = Rc::new(Cell::new(false));
    let first = WindowRef {
        xid,
        id: WindowId::try_from_raw(1).expect("a nonzero window id"),
    };
    let later = WindowRef {
        xid,
        id: WindowId::try_from_raw(2).expect("a nonzero window id"),
    };
    input.window_opened(target(&input, first, &dropped));
    input.window_opened(target(&input, later, &Rc::new(Cell::new(false))));
    assert!(
        dropped.get(),
        "the first window's handler went with its entry"
    );
}

/// The windows a pointer press reached, as the text input heard them.
#[derive(Debug, Default)]
struct PressesHeard {
    windows: CrossThreadMutex<Vec<x11rb::protocol::xproto::Window>>,
}

impl crate::owner::linux::x11::LoopText for PressesHeard {
    fn window_opened(
        &self,
        _: WindowRef,
        _: WindowScale,
        _: Option<Rc<dyn crate::owner::linux::x11::X11WindowText>>,
        _: std::rc::Weak<dyn crate::owner::linux::x11::KeyTypist>,
    ) {
    }

    fn window_closed(&self, _: WindowRef) {}

    fn event(&self, _: &x11rb::protocol::Event) {}

    fn key(&self, key: crate::owner::linux::x11::X11Key) {
        (key.deliver)();
    }

    fn pointer_pressed(&self, xid: x11rb::protocol::xproto::Window) {
        self.windows.lock().push(xid);
    }

    fn deliver(&self, _: web_time::Instant) {}

    fn deadline(&self) -> Option<web_time::Instant> {
        None
    }

    fn release(&self) {}
}

/// A button press is told to the text input before the window hears it, so
/// the keys the window holds are typed first.
#[test]
fn a_button_press_reaches_the_text_input_first() {
    let Some(connection) = Capability::X11.offered(X11Connection::connect().ok()) else {
        return;
    };
    let heard = Rc::new(PressesHeard::default());
    let input = X11Input::new(&connection, Rc::clone(&heard) as _);
    let xid = connection.root();
    let press = x11rb::protocol::xinput::ButtonPressEvent {
        event: xid,
        detail: 1,
        ..Default::default()
    };
    input.event(&x11rb::protocol::Event::XinputButtonPress(press.clone()));
    input.event(&x11rb::protocol::Event::XinputButtonRelease(press));
    assert_eq!(
        *heard.windows.lock(),
        [xid],
        "the press is told, the release is not"
    );
}

/// A change of the server's keymap marks the keymap and reads nothing: it is
/// read once, before the next key or as the turn's events end, so a burst of
/// changes costs what one costs. Counted in the requests the connection
/// makes, each of which takes the next sequence number.
#[test]
fn a_burst_of_keymap_changes_reads_the_keymap_once() {
    use x11rb::protocol::Event;
    use x11rb::protocol::xinput::KeyPressEvent;
    use x11rb::protocol::xkb::MapNotifyEvent;
    use x11rb::protocol::xproto::ConnectionExt as _;

    /// An event of a turn.
    #[derive(Clone, Copy)]
    enum LiveEvent {
        /// The server's keymap changed.
        Change,
        /// A key was pressed, in no window of the input's.
        Key,
    }

    let Some(connection) = Capability::X11.offered(X11Connection::connect().ok()) else {
        return;
    };
    let input = X11Input::new(&connection, Rc::new(KeysAsTyped));
    let probes = Cell::new(0);
    // The requests made so far, these probes aside.
    let requests_made = || {
        let cookie = connection.xcb().get_input_focus().expect("request");
        let sequence = cookie.sequence_number();
        cookie.reply().expect("the server answers");
        probes.set(probes.get() + 1);
        sequence - probes.get()
    };
    let hear = |live_event: LiveEvent| {
        let event = match live_event {
            LiveEvent::Change => Event::XkbMapNotify(MapNotifyEvent::default()),
            LiveEvent::Key => Event::XinputKeyPress(KeyPressEvent::default()),
        };
        input.event(&event);
    };

    let before = requests_made();
    hear(LiveEvent::Change);
    assert_eq!(requests_made(), before, "a change reads nothing");
    input.settle();
    let one_read = requests_made() - before;
    if Capability::XkbcommonX11
        .offered((one_read > 0).then_some(()))
        .is_none()
    {
        return;
    }

    use LiveEvent::{Change, Key};
    // (case, the events of a turn, the reads of the keymap before the events
    //  end, the reads in all)
    let table: [(&str, Vec<LiveEvent>, u64, u64); 3] = [
        ("a burst of changes", vec![Change; 1_000], 0, 1),
        (
            "keys after a burst of changes",
            vec![Change, Change, Key, Key],
            1,
            1,
        ),
        ("changes around a key", vec![Change, Key, Change], 1, 2),
    ];
    for (case, events, before_the_end, in_all) in table {
        let before = requests_made();
        events.into_iter().for_each(hear);
        assert_eq!(
            requests_made() - before,
            before_the_end * one_read,
            "{case}: read before the events end"
        );
        input.settle();
        assert_eq!(
            requests_made() - before,
            in_all * one_read,
            "{case}: read in all"
        );
    }
}

/// A window's mask reaches every event it selects: XInput 2.4's swipe end
/// (type 32) sets the first bit of a second word, which a single 32-bit word
/// cannot hold.
#[test]
fn an_event_mask_takes_a_word_for_each_thirty_two_types() {
    use x11rb::protocol::xinput::{self, XIEventMask};
    assert_eq!(
        super::event_mask(&[xinput::MOTION_EVENT, xinput::GESTURE_SWIPE_END_EVENT]),
        [
            XIEventMask::from(1_u32 << xinput::MOTION_EVENT),
            XIEventMask::from(1_u32),
        ]
    );
    assert_eq!(super::event_mask(&[]), Vec::<XIEventMask>::new());
}

/// A handler that keeps the keys it hears.
#[derive(Default)]
struct KeysHeard {
    keys: std::cell::RefCell<Vec<flui_platform::input::keyboard::KeyEvent>>,
}

impl WindowHandler for KeysHeard {
    fn input(&self, event: PlatformInput) -> DispatchEventResult {
        if let PlatformInput::Keyboard(key) = event {
            self.keys.borrow_mut().push(key);
        }
        DispatchEventResult::default()
    }

    fn state_changed(&self) {}

    fn frame_requested(&self, _request: FrameRequest) -> FrameRequestOutcome {
        FrameRequestOutcome::Declined
    }

    fn close_requested(&self) -> CloseDecision {
        CloseDecision::Close
    }

    fn closed(&self) {}

    fn surface_changed(&self, _change: SurfaceChange) {}

    fn back_requested(&self) {}
    fn location_requested(&self, _: String) {}
    fn back_gesture(&self, _: flui_platform::BackGestureEvent) {}

    fn native_view(
        &self,
        _: flui_foundation::NativeViewId,
        _: flui_platform::native_view::NativeViewEvent,
    ) {
    }
    fn menu_bar(&self, _: flui_platform::menu::MenuBarEvent) {}
    fn is_menu_entry_enabled(&self, _: flui_platform::menu::MenuEntryId) -> bool {
        false
    }
    fn lift(
        &self,
        _: flui_foundation::PressId,
    ) -> Option<flui_platform::transfer::drag::OsDragRequest> {
        None
    }

    fn popup_input(
        &self,
        _: flui_foundation::PopupId,
        _: flui_platform::PlatformInput,
    ) -> flui_platform::DispatchEventResult {
        flui_platform::DispatchEventResult::default()
    }
    fn popup(&self, _: flui_foundation::PopupId, _: flui_platform::popup::PopupEvent) {}
    fn popup_surface_changed(
        &self,
        _: flui_foundation::PopupId,
        _: flui_platform::popup::PopupSurfaceChange,
    ) {
    }
}

/// A key an input method forwards reaches its window as the key it made,
/// with the modifiers it states, on the key of the server's keymap that
/// makes it at another level; a window whose X id a later window took hears
/// none.
#[test]
fn a_forwarded_key_reaches_its_window_as_the_input_method_made_it() {
    use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState, Modifiers};

    use crate::owner::linux::x11::{ForwardedKey, KeyTypist as _};

    let Some(connection) = Capability::X11.offered(X11Connection::connect().ok()) else {
        return;
    };
    let input = X11Input::new(&connection, Rc::new(KeysAsTyped));
    let reads = input.with_state(|state| state.keyboard.is_some());
    if Capability::XkbcommonX11
        .offered(reads.then_some(()))
        .is_none()
    {
        return;
    }
    let handler = Rc::new(KeysHeard::default());
    let window = WindowRef {
        xid: connection.root(),
        id: WindowId::try_from_raw(1).expect("a nonzero window id"),
    };
    input.window_opened(InputTarget {
        window,
        delivery: Rc::new(WindowDelivery::new(
            Rc::clone(&handler) as _,
            InputCapabilities::UNAVAILABLE,
        )),
        scale: WindowScale::new(flui_foundation::geometry::DevicePixelRatio::ONE),
    });
    let shifted_f = ForwardedKey {
        keysym: u32::from('F'),
        keycode: None,
        state: 0x01,
        release: false,
    };
    input.type_key(window, shifted_f);
    input.type_key(
        window,
        ForwardedKey {
            release: true,
            ..shifted_f
        },
    );
    let gone = WindowRef {
        id: WindowId::try_from_raw(2).expect("a nonzero window id"),
        ..window
    };
    input.type_key(gone, shifted_f);
    let keys = handler.keys.borrow();
    assert_eq!(
        keys.len(),
        2,
        "the press and the release, not the gone window's: {keys:?}"
    );
    assert_eq!(keys[0].key, Key::character("F"));
    assert_eq!(
        keys[0].code,
        Code::KeyF,
        "the key that makes `F` with Shift"
    );
    assert_eq!(keys[0].modifiers, Modifiers::SHIFT);
    assert_eq!(keys[0].state, KeyState::Down(KeyPress::First));
    assert_eq!(keys[1].state, KeyState::Up);
}

/// A touchpad becomes a device at its first pinch: every window of the server
/// hears of it and has it among the devices present, not only the window the
/// pinch was over.
#[test]
fn a_device_a_gesture_brings_is_every_windows() {
    use flui_platform::input::capabilities::PointerKindSet;
    use flui_platform::input::pointer::{PointerEvent, PointerKind};
    use flui_testing::window_handler::RecordingWindowHandler;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xinput::{ConnectionExt as _, Device, DeviceType, GesturePinchBeginEvent};
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};

    let Some(connection) = Capability::X11.offered(X11Connection::connect().ok()) else {
        return;
    };
    let xcb = connection.xcb();
    let input = X11Input::new(&connection, Rc::new(KeysAsTyped));
    let pointer = xcb
        .xinput_xi_query_device(Device::ALL_MASTER)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| {
            let mut infos = reply.infos.into_iter();
            infos.find(|info| info.type_ == DeviceType::MASTER_POINTER)
        });
    // A server without XInput 2 has no such pointer.
    let Some(master) = Capability::X11.offered(pointer.map(|info| info.deviceid)) else {
        return;
    };
    let open = |id: u64| {
        let xid = xcb.generate_id().expect("an X id");
        xcb.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            xid,
            connection.root(),
            0,
            0,
            10,
            10,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .expect("request")
        .check()
        .expect("the server makes a window");
        let handler = RecordingWindowHandler::new();
        let delivery = Rc::new(WindowDelivery::new(
            handler.clone(),
            InputCapabilities::UNAVAILABLE,
        ));
        input.window_opened(InputTarget {
            window: WindowRef {
                xid,
                id: WindowId::try_from_raw(id).expect("a nonzero window id"),
            },
            delivery: Rc::clone(&delivery),
            scale: WindowScale::new(flui_foundation::geometry::DevicePixelRatio::ONE),
        });
        delivery.deliver_capability_snapshot();
        (xid, delivery, handler)
    };
    let pinched = open(1);
    let other = open(2);
    let before = other.1.input_capabilities().present();
    assert!(!before.contains(PointerKindSet::TRACKPAD));

    input.event(&x11rb::protocol::Event::XinputGesturePinchBegin(
        GesturePinchBeginEvent {
            deviceid: master,
            sourceid: master,
            event: pinched.0,
            detail: 2,
            ..Default::default()
        },
    ));

    for (name, (_, delivery, handler)) in [("the pinched", &pinched), ("the other", &other)] {
        let inputs = handler.inputs();
        assert!(
            inputs.iter().any(|input| matches!(
                input,
                PlatformInput::Pointer(PointerEvent::DeviceAdded(change))
                    if change.kind == PointerKind::Trackpad
            )),
            "{name} window heard no device: {inputs:?}"
        );
        assert!(
            inputs.iter().any(|input| matches!(
                input,
                PlatformInput::Capabilities(now)
                    if now.present() == before | PointerKindSet::TRACKPAD
            )),
            "{name} window was not told what is present: {inputs:?}"
        );
        assert_eq!(
            delivery.input_capabilities().present(),
            before | PointerKindSet::TRACKPAD
        );
    }
}
