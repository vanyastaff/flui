//! What a window delivers to its handler, one row per obligation
//! (ADR-0254 §4): the capability snapshot comes first, a delivery raised
//! inside a method waits for it in order, a panicking method keeps the queue
//! behind it and its own payload, a close can be vetoed, `closed` is the last
//! call, the window lets go of its handler when it is cleared, and its native
//! window is kept past the close only when a keep came before its host settled
//! its fate.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::generation::Generation;

use flui_foundation::{DragSessionId, IdMint, PressId, UiRuntimeId};
use flui_platform::input::capabilities::{InputCapabilities, PointerKindSet};
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::{
    CancelReason, PenTool, PointerCancel, PointerEvent, PointerId, PointerKind, PointerSignal,
    PointerSource,
};
use flui_platform::native_view::NativeViewEvent;
use flui_platform::transfer::data::{
    RepresentationDescriptor, TransferActions, TransferFormat, TransferPayload,
};
use flui_platform::transfer::drag::{DragSessionKey, OsDragRequest, OsDragTerms, ProcessNonce};
use flui_platform::{
    Availability, CloseDecision, DispatchEventResult, EventTime, FrameRequest, ImeEvent,
    PlatformInput, SurfaceChange,
};
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};

use super::{NativeFate, WindowDelivery};
use crate::input::assembly::{DeviceRegistry, NativeDevice};
use crate::owner::frame_timing::frame_request_now;
use crate::owner::wake_deadline::FrameCount;

fn ime() -> PlatformInput {
    PlatformInput::Ime(ImeEvent::Enabled)
}

fn key() -> PlatformInput {
    PlatformInput::Keyboard(KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Enter),
        Code::Enter,
        EventTime::from_nanos(0),
    ))
}

/// A host whose default for a key can wait is told once the handler left the key:
/// at once, or after the running method for a key raised inside it. A key the
/// handler takes, or one the window's close drops, has no default.
fn a_keys_default_waits_for_its_answer() {
    fn dispatch(delivery: &WindowDelivery, done: &Rc<Cell<u32>>) {
        let PlatformInput::Keyboard(key) = key() else {
            unreachable!("BUG: a key is a keyboard input");
        };
        let done = Rc::clone(done);
        delivery.dispatch_key(key, Box::new(move || done.set(done.get() + 1)));
    }
    for takes in [false, true] {
        let (delivery, handler) = window();
        let left = Rc::new(Cell::new(0));
        let (nested, seen) = (Rc::downgrade(&delivery), Rc::clone(&left));
        handler.react_to_input(move |event| {
            if matches!(event, PlatformInput::Ime(_)) {
                dispatch(&nested.upgrade().expect("live delivery"), &seen);
                assert_eq!(seen.get(), 0, "it waits for the handler");
            }
            let is_key = matches!(event, PlatformInput::Keyboard(_));
            DispatchEventResult::resolved(false, takes && is_key)
        });
        delivery.dispatch_input(ime());
        assert_eq!(left.get(), u32::from(!takes), "raised inside a method");
        dispatch(&delivery, &left);
        assert_eq!(left.get(), 2 * u32::from(!takes), "raised outside of one");
    }

    let (delivery, handler) = window();
    let left = Rc::new(Cell::new(0));
    let (nested, seen) = (Rc::downgrade(&delivery), Rc::clone(&left));
    handler.react_to_input(move |event| {
        if matches!(event, PlatformInput::Ime(_)) {
            let delivery = nested.upgrade().expect("live delivery");
            delivery.dispatch_close();
            dispatch(&delivery, &seen);
        }
        DispatchEventResult::default()
    });
    delivery.dispatch_input(ime());
    assert_eq!(left.get(), 0, "raised behind the close");
    dispatch(&delivery, &left);
    assert_eq!(left.get(), 0, "raised after it");
}

fn snapshot() -> HandlerCall {
    HandlerCall::Input(PlatformInput::Capabilities(InputCapabilities::UNAVAILABLE))
}

fn input() -> HandlerCall {
    HandlerCall::Input(ime())
}

/// A window's delivery to a recording handler.
fn window() -> (Rc<WindowDelivery>, Rc<RecordingWindowHandler>) {
    let handler = RecordingWindowHandler::new();
    let delivery = Rc::new(WindowDelivery::new(
        handler.clone(),
        InputCapabilities::UNAVAILABLE,
    ));
    (delivery, handler)
}

/// The handler's first input is the capability snapshot, whether its window
/// delivers it at open or an input arrives first; it is delivered once.
fn the_capability_snapshot_is_the_first_input() {
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();
    delivery.deliver_capability_snapshot();
    delivery.dispatch_input(ime());
    assert_eq!(handler.take_calls(), [snapshot(), input()]);

    let (delivery, handler) = window();
    delivery.dispatch_state_changed();
    delivery.dispatch_input(ime());
    delivery.deliver_capability_snapshot();
    assert_eq!(
        handler.take_calls(),
        [HandlerCall::StateChanged, snapshot(), input()],
        "an input that arrives before the open delivered the snapshot carries it"
    );
}

/// The drag of a text.
fn request() -> OsDragRequest {
    let runtime = UiRuntimeId::new_gen(3, Generation::FIRST.next().expect("generation two"));
    let key = DragSessionKey::new(
        ProcessNonce::from_raw(NonZeroU64::MIN),
        runtime,
        DragSessionId::from_wire(NonZeroU64::MIN),
    );
    let text = RepresentationDescriptor {
        format: TransferFormat::Text,
        declared_len: None,
    };
    let terms = OsDragTerms::try_new(key, vec![text], TransferActions::COPY).expect("valid terms");
    let serve = Box::new(|_| Ok(TransferPayload::Text("card".into())));
    OsDragRequest::new(terms, None, serve, Box::new(|_| ()))
}

/// A platform that asks for the drag of a press is answered by the handler, but not while a
/// method of it runs, whose event is what the platform's own loop turned inside of.
fn a_lift_is_answered_outside_a_method_alone() {
    let press = IdMint::<PressId>::new().next().expect("a fresh mint");
    let (delivery, handler) = window();
    handler.react_to_lift(|_| Some(request()));
    let (nested, answered) = (Rc::downgrade(&delivery), Rc::new(Cell::new(None)));
    let inside = Rc::clone(&answered);
    handler.react_to_input(move |event| {
        if matches!(event, PlatformInput::Ime(_)) {
            let delivery = nested.upgrade().expect("live delivery");
            inside.set(Some(delivery.lift(press).is_some()));
        }
        DispatchEventResult::default()
    });
    delivery.dispatch_input(ime());
    assert_eq!(answered.get(), Some(false));
    assert_eq!(handler.take_calls(), [snapshot(), input()]);

    assert!(delivery.lift(press).is_some());
    assert_eq!(handler.take_calls(), [HandlerCall::Lift(press)]);
}

/// An input that carries the snapshot is delivered even when the snapshot
/// panics, and the snapshot's panic, the first failure, resumes afterwards
/// rather than being logged away; the input's own answer is kept.
fn a_panicking_snapshot_resumes_after_the_input_it_precedes() {
    let (delivery, handler) = window();
    handler.react_to_input(|input| {
        assert!(
            !matches!(input, PlatformInput::Capabilities(_)),
            "the snapshot fails"
        );
        DispatchEventResult::DEFERRED
    });
    let payload = catch_unwind(AssertUnwindSafe(|| delivery.dispatch_input(ime())))
        .expect_err("the snapshot's panic resumes");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("the snapshot fails")
    );
    assert_eq!(
        handler.take_calls(),
        [snapshot(), input()],
        "the input was delivered"
    );
    delivery.dispatch_input(ime());
    assert_eq!(
        handler.take_calls(),
        [input()],
        "the snapshot is not retried"
    );
}

/// Capabilities set before the snapshot is delivered become the snapshot;
/// a change after it is an input in order with the input around it.
fn a_capability_change_is_ordered_with_the_input() {
    let (delivery, handler) = window();
    let touch = InputCapabilities::builder()
        .pen(Availability::Native)
        .build();
    delivery.set_input_capabilities(touch);
    delivery.deliver_capability_snapshot();
    delivery.dispatch_input(ime());
    delivery.set_input_capabilities(InputCapabilities::UNAVAILABLE);
    let inputs = handler.inputs();
    assert_eq!(inputs.len(), 3, "{inputs:?}");
    assert!(matches!(inputs[0], PlatformInput::Capabilities(c) if c == touch));
    assert!(matches!(inputs[1], PlatformInput::Ime(_)));
    assert!(
        matches!(inputs[2], PlatformInput::Capabilities(c) if c == InputCapabilities::UNAVAILABLE)
    );
}

/// One device the tests' registry knows, by the label a host gives it.
const DEVICE: NativeDevice = NativeDevice(7);
const PEN: PointerKind = PointerKind::Pen { tool: PenTool::Tip };

/// A delivery that reads its devices from a registry, its snapshot
/// delivered.
fn window_with_devices() -> (
    Rc<WindowDelivery>,
    Rc<RecordingWindowHandler>,
    Rc<RefCell<DeviceRegistry>>,
) {
    let (delivery, handler) = window();
    let registry = Rc::new(RefCell::new(DeviceRegistry::default()));
    delivery.read_devices_through(Rc::downgrade(&registry), |registry| {
        registry.borrow().present()
    });
    delivery.deliver_capability_snapshot();
    let _ = handler.take_calls();
    (delivery, handler, registry)
}

/// The pen comes: the event the host delivers for it.
fn added(registry: &RefCell<DeviceRegistry>) -> PlatformInput {
    let change = registry
        .borrow_mut()
        .add_device(DEVICE, PEN, EventTime::from_nanos(1))
        .expect("a device not known yet");
    PlatformInput::Pointer(PointerEvent::DeviceAdded(change))
}

/// The pen goes: the event the host delivers for it.
fn removed(registry: &RefCell<DeviceRegistry>) -> PlatformInput {
    let change = registry
        .borrow_mut()
        .remove_device(DEVICE, EventTime::from_nanos(2))
        .expect("the device is known");
    PlatformInput::Pointer(PointerEvent::DeviceRemoved(change))
}

/// What the handler heard, by name; capabilities as the kinds present.
fn heard(handler: &RecordingWindowHandler) -> Vec<String> {
    handler
        .take_calls()
        .into_iter()
        .map(|call| match call {
            HandlerCall::Input(PlatformInput::Capabilities(capabilities)) => {
                format!("present {:?}", capabilities.present())
            }
            HandlerCall::Input(PlatformInput::Pointer(event)) => match event {
                PointerEvent::DeviceAdded(_) => "added".to_owned(),
                PointerEvent::DeviceRemoved(_) => "removed".to_owned(),
                PointerEvent::Cancel(_) => "cancelled".to_owned(),
                PointerEvent::Leave(_) => "left".to_owned(),
                other => format!("{other:?}"),
            },
            other => format!("{other:?}"),
        })
        .collect()
}

fn present(kinds: PointerKindSet) -> String {
    format!("present {kinds:?}")
}

/// A device that comes or goes changes what the handler was told is present,
/// right behind its own event and with nothing said by the host: the cancels
/// that end a removed device's contacts come before both, and an event that
/// changes nothing says nothing.
fn the_devices_present_follow_the_events_of_their_registry() {
    let (delivery, handler, registry) = window_with_devices();
    let pen = PointerSource::new(PointerId::try_from(5_u64).expect("nonzero"), PEN);
    let at = EventTime::from_nanos(2);
    delivery.dispatch_input(added(&registry));
    delivery.dispatch_input(PlatformInput::Pointer(PointerEvent::Leave(
        PointerSignal::new(pen, at),
    )));
    let removal = removed(&registry);
    assert_eq!(
        delivery.input_capabilities().present(),
        PointerKindSet::empty(),
        "a read says what is there now"
    );
    delivery.dispatch_input(PlatformInput::Pointer(PointerEvent::Cancel(
        PointerCancel::new(pen, at, CancelReason::DeviceRemoved),
    )));
    delivery.dispatch_input(removal);
    assert_eq!(
        heard(&handler),
        [
            "added".to_owned(),
            present(PointerKindSet::PEN),
            "left".to_owned(),
            "cancelled".to_owned(),
            "removed".to_owned(),
            present(PointerKindSet::empty()),
        ]
    );
}

/// A handler that panics on a device's event still hears what is present
/// after it, and its panic resumes.
fn a_panic_on_a_devices_event_keeps_what_is_present() {
    let (delivery, handler, registry) = window_with_devices();
    handler.react_to_input(|input| {
        assert!(
            matches!(input, PlatformInput::Capabilities(_)),
            "the event fails"
        );
        DispatchEventResult::default()
    });
    let event = added(&registry);
    let payload = catch_unwind(AssertUnwindSafe(|| delivery.dispatch_input(event)))
        .expect_err("the event's panic resumes");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("the event fails")
    );
    assert_eq!(
        heard(&handler),
        ["added".to_owned(), present(PointerKindSet::PEN)]
    );
}

/// What the backend can deliver changes without forgetting the devices, and
/// saying the same again says nothing.
fn a_change_of_what_is_available_keeps_the_devices() {
    let (delivery, handler, registry) = window_with_devices();
    delivery.dispatch_input(added(&registry));
    let _ = handler.take_calls();
    let table = InputCapabilities::builder()
        .pen(Availability::Native)
        .build();
    delivery.set_input_capabilities(table);
    delivery.set_input_capabilities(table);
    let told = table.with_present(PointerKindSet::PEN);
    assert_eq!(delivery.input_capabilities(), told);
    let inputs = handler.inputs();
    assert!(
        matches!(inputs[..], [.., PlatformInput::Capabilities(c)] if c == told),
        "{inputs:?}"
    );
    assert_eq!(handler.take_calls().len(), 1, "one change, told once");
}

/// A device that arrives while the handler runs, behind a change of what is
/// available the handler caused itself: whatever the queue holds, the last
/// thing the handler hears is what is there.
fn the_last_capabilities_heard_are_the_current_ones() {
    let (delivery, handler, registry) = window_with_devices();
    let table = InputCapabilities::builder()
        .pen(Availability::Native)
        .build();
    let raised = Cell::new(false);
    let (weak, devices) = (Rc::downgrade(&delivery), Rc::clone(&registry));
    handler.react_to_input(move |_| {
        if !raised.replace(true) {
            let delivery = weak.upgrade().expect("the window is open");
            delivery.set_input_capabilities(table);
            delivery.dispatch_input(added(&devices));
        }
        DispatchEventResult::default()
    });
    let pen = PointerSource::new(PointerId::try_from(5_u64).expect("nonzero"), PEN);
    delivery.dispatch_input(PlatformInput::Pointer(PointerEvent::Leave(
        PointerSignal::new(pen, EventTime::from_nanos(1)),
    )));
    let told: Vec<_> = handler
        .inputs()
        .into_iter()
        .filter_map(|input| match input {
            PlatformInput::Capabilities(capabilities) => Some(capabilities),
            _ => None,
        })
        .collect();
    assert_eq!(
        told.last(),
        Some(&table.with_present(PointerKindSet::PEN)),
        "{told:?}"
    );
    assert_eq!(told.last(), Some(&delivery.input_capabilities()));
}

/// What became of a native view waits for the method that runs, and a closed window hears of none.
fn a_native_views_report_waits_for_the_running_method() {
    let (delivery, handler) = window();
    let view = flui_foundation::IdMint::new().next().expect("a fresh mint");
    let host = Rc::downgrade(&delivery);
    handler.react_to_input(move |event| {
        if matches!(event, PlatformInput::Ime(_)) {
            let delivery = host.upgrade().expect("live delivery");
            delivery.dispatch_native_view(view, NativeViewEvent::Ready);
        }
        DispatchEventResult::default()
    });
    delivery.dispatch_input(ime());
    let ready = HandlerCall::NativeView(view, NativeViewEvent::Ready);
    assert_eq!(handler.take_calls(), [snapshot(), input(), ready]);
    delivery.dispatch_close();
    handler.take_calls();
    delivery.dispatch_native_view(view, NativeViewEvent::Placed);
    assert_eq!(handler.take_calls(), []);
}

/// What a host does to what the handler holds waits for the method that runs, and is heard after it;
/// outside of one, and once the window closed, it runs at once.
fn the_work_of_a_host_waits_for_the_running_method() {
    let (delivery, handler) = window();
    let done = Rc::new(Cell::new(0));
    let work = {
        let (delivery, done) = (Rc::downgrade(&delivery), Rc::clone(&done));
        move || {
            let done = Rc::clone(&done);
            let told = Weak::clone(&delivery);
            let work = move || {
                done.set(done.get() + 1);
                let delivery = told.upgrade().expect("live delivery");
                delivery.dispatch_state_changed();
            };
            let delivery = delivery.upgrade().expect("live delivery");
            delivery.between_methods(work);
        }
    };
    let (nested, seen) = (work.clone(), Rc::clone(&done));
    handler.react_to_input(move |event| {
        if matches!(event, PlatformInput::Ime(_)) {
            nested();
            assert_eq!(seen.get(), 0, "it waits for the handler");
        }
        DispatchEventResult::default()
    });
    delivery.dispatch_input(ime());
    assert_eq!(done.get(), 1);
    assert_eq!(
        handler.take_calls(),
        [snapshot(), input(), HandlerCall::StateChanged]
    );
    work();
    assert_eq!(done.get(), 2);
    delivery.dispatch_close();
    work();
    assert_eq!(done.get(), 3, "a closed window's popups go too");
}

/// Each method of the handler raises a delivery of every kind from inside
/// itself: none runs inside it, each runs after it returns, in the order
/// raised; a nested input is answered with its deferred form, a key with the
/// one that lets the platform default run.
fn a_delivery_raised_inside_a_method_waits_for_it() {
    type Raise = fn(&RecordingWindowHandler, Weak<WindowDelivery>, Rc<Cell<Option<bool>>>);
    type Trigger = fn(&WindowDelivery);
    fn raise_all(delivery: &WindowDelivery, answers: &Cell<Option<bool>>) {
        let nested = delivery.dispatch_input(ime());
        let nested_key = delivery.dispatch_input(key());
        answers.set(Some(
            nested == DispatchEventResult::DEFERRED
                && nested_key == DispatchEventResult::DEFERRED_UNHANDLED,
        ));
        delivery.dispatch_request_frame();
        delivery.dispatch_state_changed();
        delivery.dispatch_surface_change(SurfaceChange::Rebuild);
    }
    let rows: [(&str, Raise, Trigger); 4] = [
        (
            "input",
            |handler, delivery, answers| {
                let first = Cell::new(true);
                handler.react_to_input(move |event| {
                    if matches!(event, PlatformInput::Ime(_)) && first.replace(false) {
                        let delivery = delivery.upgrade().expect("live delivery");
                        raise_all(&delivery, &answers);
                    }
                    DispatchEventResult::default()
                });
            },
            |delivery| {
                delivery.dispatch_input(ime());
            },
        ),
        (
            "state changed",
            |handler, delivery, answers| {
                let first = Cell::new(true);
                handler.react_to_state_change(move || {
                    if first.replace(false) {
                        raise_all(&delivery.upgrade().expect("live delivery"), &answers);
                    }
                });
            },
            WindowDelivery::dispatch_state_changed,
        ),
        (
            "frame requested",
            |handler, delivery, answers| {
                let first = Cell::new(true);
                handler.react_to_frame(move |_| {
                    if first.replace(false) {
                        raise_all(&delivery.upgrade().expect("live delivery"), &answers);
                    }
                });
            },
            WindowDelivery::dispatch_request_frame,
        ),
        (
            "surface changed",
            |handler, delivery, answers| {
                let first = Cell::new(true);
                handler.react_to_surface_change(move |_| {
                    if first.replace(false) {
                        raise_all(&delivery.upgrade().expect("live delivery"), &answers);
                    }
                });
            },
            |delivery| delivery.dispatch_surface_change(SurfaceChange::Release),
        ),
    ];
    for (method, raise, deliver) in rows {
        let (delivery, handler) = window();
        delivery.deliver_capability_snapshot();
        handler.take_calls();
        let answers = Rc::new(Cell::new(None));
        raise(&handler, Rc::downgrade(&delivery), Rc::clone(&answers));
        deliver(&delivery);
        let calls = handler.take_calls();
        let tail = &calls[1..];
        assert!(
            matches!(
                tail,
                [
                    HandlerCall::Input(PlatformInput::Ime(_)),
                    HandlerCall::Input(PlatformInput::Keyboard(_)),
                    HandlerCall::FrameRequested(_),
                    HandlerCall::StateChanged,
                    HandlerCall::SurfaceChanged(SurfaceChange::Rebuild),
                ]
            ),
            "{method}: {calls:?}"
        );
        assert_eq!(answers.get(), Some(true), "{method}: the nested answers");
    }
}

/// A method that panics is contained at the call point: every delivery
/// queued behind it still reaches the handler, the first panic resumes
/// afterwards, and a second one does not replace it.
fn a_panicking_method_keeps_the_queue_and_its_payload() {
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();
    handler.take_calls();
    let weak = Rc::downgrade(&delivery);
    handler.react_to_input(move |_| {
        let delivery = weak.upgrade().expect("live delivery");
        delivery.dispatch_state_changed();
        delivery.dispatch_frame(frame_request_now());
        delivery.dispatch_close();
        panic!("the first failure");
    });
    handler.react_to_state_change(|| panic!("a later failure"));
    let failure = catch_unwind(AssertUnwindSafe(|| delivery.dispatch_input(ime())))
        .expect_err("the input's panic resumes");
    assert_eq!(
        flui_foundation::panic::payload_text(failure.as_ref()),
        Some("the first failure")
    );
    let calls = handler.take_calls();
    assert!(
        matches!(
            calls.as_slice(),
            [
                HandlerCall::Input(_),
                HandlerCall::StateChanged,
                HandlerCall::FrameRequested(_),
                HandlerCall::Closed,
            ]
        ),
        "the queued tail was lost: {calls:?}"
    );
}

fn never_closed() -> impl FnOnce() + Send + 'static {
    || panic!("a request answered at once is closed by its caller")
}

/// The handler decides a close request. A request raised while one of its
/// methods runs is never asked inside it: the window is kept for now, the
/// request is asked after the method returns, and granted then, the window
/// closes by its deferred close; refused, it stays. What the handler raises
/// while it answers a close request waits for the answer too.
fn a_close_request_is_the_handlers_to_decide() {
    let (delivery, handler) = window();
    handler.react_to_close_request(|| CloseDecision::KeepOpen);
    assert_eq!(
        delivery.dispatch_close_request(never_closed()),
        CloseDecision::KeepOpen,
        "a veto keeps the window"
    );
    handler.react_to_close_request(|| CloseDecision::Close);
    assert_eq!(
        delivery.dispatch_close_request(never_closed()),
        CloseDecision::Close,
        "the handler closes it"
    );

    for (granted, closes) in [(CloseDecision::Close, 1), (CloseDecision::KeepOpen, 0)] {
        let (delivery, handler) = window();
        let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let answered = Rc::new(Cell::new(None));
        let (weak, closing, heard) = (
            Rc::downgrade(&delivery),
            Arc::clone(&closed),
            Rc::clone(&answered),
        );
        let asked_inside = Rc::new(Cell::new(false));
        let asking = Rc::clone(&asked_inside);
        let inside = Rc::new(Cell::new(false));
        let running = Rc::clone(&inside);
        handler.react_to_close_request(move || {
            asking.set(running.get());
            granted
        });
        let running = Rc::clone(&inside);
        delivery.deliver_capability_snapshot();
        handler.react_to_input(move |_| {
            running.set(true);
            let closing = Arc::clone(&closing);
            heard.set(Some(
                weak.upgrade()
                    .expect("live delivery")
                    .dispatch_close_request(move || {
                        closing.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }),
            ));
            running.set(false);
            DispatchEventResult::default()
        });
        delivery.dispatch_input(ime());
        assert_eq!(
            answered.get(),
            Some(CloseDecision::KeepOpen),
            "{granted:?}: a request raised inside `input` keeps the window for now"
        );
        assert!(
            !asked_inside.get(),
            "{granted:?}: the request was asked inside `input`"
        );
        assert_eq!(handler.count(&HandlerCall::CloseRequested), 1);
        assert_eq!(
            closed.load(std::sync::atomic::Ordering::SeqCst),
            closes,
            "{granted:?}: the deferred close follows the handler's answer"
        );
    }

    // Input raised while the handler answers a close request is delivered
    // after the answer, not inside it.
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();
    let weak = Rc::downgrade(&delivery);
    handler.react_to_close_request(move || {
        weak.upgrade().expect("live delivery").dispatch_input(ime());
        CloseDecision::KeepOpen
    });
    delivery.dispatch_close_request(never_closed());
    assert_eq!(
        handler.take_calls(),
        [snapshot(), HandlerCall::CloseRequested, input()],
        "the input waited for the answer"
    );
}

/// `closed` is called once and is the last call; a window cleared lets go of
/// its handler, after the deliveries queued ahead of the clear, a clear made
/// inside a method included.
fn closed_is_the_last_call_and_the_window_lets_go() {
    let (delivery, handler) = window();
    delivery.dispatch_close();
    delivery.dispatch_close();
    delivery.dispatch_state_changed();
    delivery.dispatch_input(ime());
    assert_eq!(handler.take_calls(), [HandlerCall::Closed]);
    delivery.clear();
    assert_eq!(Rc::strong_count(&handler), 1, "the window kept its handler");

    let (delivery, handler) = window();
    let weak = Rc::downgrade(&delivery);
    let released = Rc::new(RefCell::new(None));
    let notice = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let retired = Arc::clone(&notice);
    let seen = Rc::clone(&released);
    let held = Rc::downgrade(&handler);
    handler.react_to_frame(move |_| {
        let delivery = weak.upgrade().expect("live delivery");
        delivery.dispatch_close();
        let retired = Arc::clone(&retired);
        delivery.clear_then(move || retired.store(true, std::sync::atomic::Ordering::SeqCst));
        *seen.borrow_mut() = Some(held.strong_count());
    });
    let handler_weak = Rc::downgrade(&handler);
    drop(handler);
    delivery.dispatch_request_frame();
    assert!(
        released.borrow().is_some_and(|count| count > 0),
        "the handler was dropped inside its own method"
    );
    assert!(
        notice.load(std::sync::atomic::Ordering::SeqCst),
        "the retirement notice ran"
    );
    assert_eq!(
        handler_weak.strong_count(),
        0,
        "a cleared window still holds its handler"
    );
    // A delivery after the clear reaches nothing.
    assert_eq!(
        delivery.dispatch_input(ime()),
        DispatchEventResult::default()
    );
    assert_eq!(
        delivery.dispatch_close_request(never_closed()),
        CloseDecision::Close,
        "with no handler the close goes ahead"
    );
}

/// A frame is counted when the handler's `frame_requested` produced one, not
/// when it declined or no handler took it.
fn a_frame_counts_when_the_handler_runs() {
    let handler = RecordingWindowHandler::new();
    let frames = FrameCount::default();
    let delivery = WindowDelivery::counting_frames(
        handler.clone(),
        InputCapabilities::UNAVAILABLE,
        frames.clone(),
    );
    let counted = || frames.get();
    delivery.dispatch_frame(FrameRequest::new(EventTime::from_nanos(1)));
    assert_eq!(counted(), 0, "a declined frame serviced nothing");
    handler.react_to_frame(|_| {});
    delivery.dispatch_frame(FrameRequest::new(EventTime::from_nanos(2)));
    assert_eq!(counted(), 1, "a produced frame counts");
    delivery.clear();
    delivery.dispatch_request_frame();
    assert_eq!(counted(), 1, "no handler, no frame");
}

/// A frame the handler answered `Failed` (it contained its own panic) is
/// counted as one that ran, as a panicking one is, and nothing unwinds into
/// whatever asked for it.
fn a_failed_frame_counts_and_does_not_unwind() {
    struct FailedFrames;
    impl flui_platform::WindowHandler for FailedFrames {
        fn input(&self, _: PlatformInput) -> DispatchEventResult {
            DispatchEventResult::default()
        }
        fn state_changed(&self) {}
        fn frame_requested(&self, _: FrameRequest) -> flui_platform::FrameOutcome {
            flui_platform::FrameOutcome::Failed
        }
        fn close_requested(&self) -> CloseDecision {
            CloseDecision::Close
        }
        fn closed(&self) {}
        fn surface_changed(&self, _: SurfaceChange) {}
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
    let frames = FrameCount::default();
    let delivery = WindowDelivery::counting_frames(
        Rc::new(FailedFrames),
        InputCapabilities::UNAVAILABLE,
        frames.clone(),
    );
    delivery.dispatch_frame(FrameRequest::new(EventTime::from_nanos(1)));
    assert_eq!(
        frames.get(),
        1,
        "a failed frame had its chance at what was due"
    );
}

/// A revision a read of the window published is announced, and never from
/// the read: the caller may hold a borrow the handler takes again. It waits
/// in the FIFO for the owner turn the delivery asks for; where the loop gives
/// the window none it goes ahead of the window's next delivery, so a frame
/// never runs before the state change it follows; and raised from inside a
/// method of the handler it follows that method.
fn a_revision_a_read_published_is_announced_at_the_owners_turn() {
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();

    // No turn to ask for: the next delivery carries it first.
    delivery.state_changed_after_read();
    assert_eq!(handler.calls(), [snapshot()], "nothing ran from the read");
    delivery.dispatch_request_frame();
    let calls = handler.take_calls();
    assert_eq!(calls[..2], [snapshot(), HandlerCall::StateChanged]);
    assert!(
        matches!(calls[2..], [HandlerCall::FrameRequested(_)]),
        "the state change, then the frame: {calls:?}"
    );

    // A turn to ask for: it is asked, and the turn delivers.
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let asking = Arc::clone(&asked);
    delivery.resume_through(Arc::new(move || {
        asking.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    delivery.state_changed_after_read();
    assert_eq!(handler.calls(), [], "nothing ran from the read");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    delivery.deliver_queued();
    assert_eq!(handler.take_calls(), [HandlerCall::StateChanged]);

    // A handler that reads its window from inside a method: the revision
    // that read published is announced after the method returns.
    let reading = Rc::downgrade(&delivery);
    let reads = Cell::new(0);
    handler.react_to_state_change(move || {
        if reads.replace(reads.get() + 1) == 0
            && let Some(delivery) = reading.upgrade()
        {
            delivery.state_changed_after_read();
        }
    });
    delivery.dispatch_state_changed();
    assert_eq!(
        handler.take_calls(),
        [HandlerCall::StateChanged, HandlerCall::StateChanged],
        "the running drain delivered the one the read owed"
    );
}
/// An input the owner raises is answered with the handler's answer to that
/// input, even when an unannounced read queued a delivery ahead of it and the
/// handler itself queues nested deliveries behind it in the same drain.
fn an_input_is_answered_with_its_own_result() {
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();
    let taken = DispatchEventResult::resolved(false, true);
    let passed = DispatchEventResult::resolved(true, false);
    let nested = Rc::downgrade(&delivery);
    handler.react_to_input(move |event| match event {
        PlatformInput::Keyboard(_) => {
            if let Some(delivery) = nested.upgrade() {
                assert_eq!(
                    delivery.dispatch_input(ime()),
                    DispatchEventResult::DEFERRED,
                    "a nested input queued behind a running handler is deferred"
                );
                delivery.state_changed_after_read();
            }
            taken
        }
        _ => passed,
    });
    // No owner turn is asked for: the owner's next delivery drains it ahead
    // of its own event.
    delivery.state_changed_after_read();
    assert_eq!(
        delivery.dispatch_input(key()),
        taken,
        "the key's caller heard its own answer after draining both ahead and behind"
    );
    assert_eq!(
        handler.calls(),
        [
            snapshot(),
            HandlerCall::StateChanged,
            HandlerCall::Input(key()),
            HandlerCall::Input(ime()),
            HandlerCall::StateChanged,
        ],
        "ahead, own and behind deliveries ran in FIFO order"
    );
}

/// The hook a loop asks for after each run of a window's FIFO is called once
/// per run, after an input and after a frame, and after a frame that unwinds:
/// the UIKit loop asks for its wake deadline there, and a run it misses
/// leaves a deadline nobody asks for.
fn the_run_hook_follows_every_run_an_unwinding_one_too() {
    thread_local! {
        static RUNS: Cell<u32> = const { Cell::new(0) };
    }
    fn count() {
        RUNS.with(|runs| runs.set(runs.get() + 1));
    }
    let runs = || RUNS.with(Cell::get);
    let handler = RecordingWindowHandler::new();
    let delivery =
        WindowDelivery::new(handler.clone(), InputCapabilities::UNAVAILABLE).after_each_run(count);
    delivery.dispatch_input(ime());
    assert_eq!(runs(), 1, "an input's run");
    handler.react_to_frame(|_| {});
    delivery.dispatch_request_frame();
    assert_eq!(runs(), 2, "a frame's run");
    handler.react_to_frame(|_| panic!("a frame that unwinds"));
    let unwound = catch_unwind(AssertUnwindSafe(|| delivery.dispatch_request_frame()));
    assert!(unwound.is_err(), "the frame's panic resumes");
    assert_eq!(runs(), 3, "a run that unwinds");
}

/// Location requests and predictive-back gestures delivered through
/// `WindowDelivery` ride the window's FIFO behind any running handler method,
/// run configured reactions with no borrow held, and drop cleanly after `closed`.
fn a_location_request_and_back_gesture_ride_the_windows_fifo() {
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();
    let started = flui_platform::BackGestureEvent::Started {
        edge: flui_platform::BackGestureEdge::Left,
        touch_x: 4.0,
        touch_y: 120.0,
    };
    let committed = flui_platform::BackGestureEvent::Committed;

    let nested_from_input = Rc::downgrade(&delivery);
    handler.react_to_input(move |_| {
        if let Some(delivery) = nested_from_input.upgrade() {
            delivery.dispatch_location_requested("/note/7".to_owned());
            delivery.dispatch_back_gesture(started);
        }
        DispatchEventResult::default()
    });
    let nested_from_location = Rc::downgrade(&delivery);
    let seen_locations = Rc::new(RefCell::new(Vec::new()));
    let sl = Rc::clone(&seen_locations);
    handler.react_to_location_request(move |loc| {
        sl.borrow_mut().push(loc);
        if let Some(delivery) = nested_from_location.upgrade() {
            delivery.dispatch_back_gesture(committed);
        }
    });
    let seen_gestures = Rc::new(RefCell::new(Vec::new()));
    let sg = Rc::clone(&seen_gestures);
    handler.react_to_back_gesture(move |ev| {
        sg.borrow_mut().push(ev);
    });

    let _ = delivery.dispatch_input(ime());
    assert_eq!(
        handler.take_calls(),
        [
            snapshot(),
            HandlerCall::Input(ime()),
            HandlerCall::LocationRequested("/note/7".to_owned()),
            HandlerCall::BackGesture(started),
            HandlerCall::BackGesture(committed),
        ],
        "location and back-gesture dispatches follow FIFO order across nested reactions"
    );
    assert_eq!(*seen_locations.borrow(), ["/note/7".to_owned()]);
    assert_eq!(*seen_gestures.borrow(), [started, committed]);

    delivery.dispatch_close();
    delivery.dispatch_location_requested("/after-close".to_owned());
    delivery.dispatch_back_gesture(flui_platform::BackGestureEvent::Cancelled);
    assert_eq!(
        handler.take_calls(),
        [HandlerCall::Closed],
        "nothing reaches the handler after closed"
    );
}

/// The run hook follows each run whatever it delivered: input alone, a state
/// change, a surface change, a declined, a failed and an unwound frame, once
/// each; a run that delivers input and the state change raised inside it ends
/// in one call. AppKit's pump and UIKit's loop look at the wake deadline
/// there. Red-check: call the hook after each delivery too.
/// ```diff
/// src/owner/window_delivery.rs
///  fn deliver(&self, delivery: Delivery) -> Option<DispatchEventResult> {
/// +        let _per_delivery = AfterRun(self.run_hook.clone());
/// ```
fn the_run_hook_follows_each_run_whatever_it_delivered() {
    struct FailedFrames;
    impl flui_platform::WindowHandler for FailedFrames {
        fn input(&self, _: PlatformInput) -> DispatchEventResult {
            DispatchEventResult::default()
        }
        fn state_changed(&self) {}
        fn frame_requested(&self, _: FrameRequest) -> flui_platform::FrameOutcome {
            flui_platform::FrameOutcome::Failed
        }
        fn close_requested(&self) -> CloseDecision {
            CloseDecision::Close
        }
        fn closed(&self) {}
        fn surface_changed(&self, _: SurfaceChange) {}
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
    let runs = Rc::new(Cell::new(0_u32));
    let counting = |runs: &Rc<Cell<u32>>| {
        let runs = Rc::clone(runs);
        move || runs.set(runs.get() + 1)
    };

    let handler = RecordingWindowHandler::new();
    let delivery = Rc::new(
        WindowDelivery::new(handler.clone(), InputCapabilities::UNAVAILABLE)
            .after_each_run(counting(&runs)),
    );
    let _ = delivery.dispatch_input(ime());
    assert_eq!(runs.get(), 1, "a run of input alone");
    delivery.dispatch_state_changed();
    assert_eq!(runs.get(), 2, "a state change's run");
    delivery.dispatch_surface_change(SurfaceChange::Rebuild);
    assert_eq!(runs.get(), 3, "a surface change's run");
    delivery.dispatch_request_frame();
    assert_eq!(runs.get(), 4, "a declined frame's run");
    let raising = Rc::downgrade(&delivery);
    handler.react_to_input(move |_| {
        if let Some(delivery) = raising.upgrade() {
            delivery.dispatch_state_changed();
        }
        DispatchEventResult::default()
    });
    let _ = delivery.dispatch_input(ime());
    assert_eq!(
        handler.count(&HandlerCall::StateChanged),
        2,
        "the state change raised inside the input was delivered"
    );
    assert_eq!(runs.get(), 5, "an input and its state change: one run");
    handler.react_to_frame(|_| panic!("a frame that unwinds"));
    let unwound = catch_unwind(AssertUnwindSafe(|| delivery.dispatch_request_frame()));
    assert!(unwound.is_err(), "the frame's panic resumes");
    assert_eq!(runs.get(), 6, "a run that unwinds");

    let failed = WindowDelivery::new(Rc::new(FailedFrames), InputCapabilities::UNAVAILABLE)
        .after_each_run(counting(&runs));
    failed.dispatch_request_frame();
    assert_eq!(runs.get(), 7, "a failed frame's run");
}

/// A keep that reaches the window before its host settles the native
/// window's fate keeps it, once; the settle answers `Keep` every time after.
/// A keep after the settle, or after a settle the OS's destruction made,
/// changes nothing, and the settle goes on answering `Destroy`. Red-check:
/// have `Retirement::keep_past_close` store nothing.
/// ```diff
/// src/owner/window_delivery.rs
/// -        self.0
/// -            .fate
/// -            .compare_exchange(
/// -                Fate::UNDECIDED,
/// -                Fate::KEPT,
/// -                Ordering::SeqCst,
/// -                Ordering::SeqCst,
/// -            )
/// -            .is_ok()
/// +        self.0.fate.load(Ordering::SeqCst) == Fate::UNDECIDED
/// ```
/// Or have `settle` answer `Destroy` whatever the keep did.
/// ```diff
/// src/owner/window_delivery.rs
/// -            Err(Fate::KEPT) => NativeFate::Keep,
/// +            Err(Fate::KEPT) => NativeFate::Destroy,
/// ```
fn a_keep_before_the_settle_keeps_the_native_window_once() {
    let (delivery, _handler) = window();
    let retirement = delivery.retirement();
    assert!(!retirement.is_kept(), "nothing kept before a keep");
    assert!(retirement.keep_past_close(), "the first keep keeps it");
    assert!(!retirement.keep_past_close(), "a second keep does nothing");
    assert!(
        delivery.retirement().is_kept(),
        "every clone of the retirement reads the keep"
    );
    assert_eq!(retirement.settle(), NativeFate::Keep);
    assert_eq!(retirement.settle(), NativeFate::Keep, "the fate stays");

    let (delivery, _handler) = window();
    let retirement = delivery.retirement();
    assert_eq!(retirement.settle(), NativeFate::Destroy);
    assert!(
        !retirement.keep_past_close(),
        "a keep after the window was destroyed does nothing"
    );
    assert!(!retirement.is_kept());
    assert_eq!(retirement.settle(), NativeFate::Destroy, "the fate stays");
}

/// A window cleared settles its native window's fate once the handler let
/// go: a keep recorded while it was open stands, and a keep after the clear
/// does nothing.
fn a_clear_settles_the_native_window_after_the_release() {
    let (delivery, _handler) = window();
    let retirement = delivery.retirement();
    assert!(
        retirement.keep_past_close(),
        "a keep while open is recorded"
    );
    delivery.clear();
    assert_eq!(
        retirement.settle(),
        NativeFate::Keep,
        "the open keep stands"
    );

    let (delivery, _handler) = window();
    let retirement = delivery.retirement();
    delivery.clear();
    assert!(
        !retirement.keep_past_close(),
        "a keep after the clear let go of the handler does nothing"
    );
    assert_eq!(retirement.settle(), NativeFate::Destroy);
}

/// One row per obligation of a window's handler, as its window delivers
/// them.
/// A system Back the shell raises while a method of the handler runs is
/// queued behind it, in order, never run inside it; after `closed` it reaches
/// nothing.
fn a_back_request_rides_the_windows_fifo() {
    let (delivery, handler) = window();
    delivery.deliver_capability_snapshot();
    let nested = Rc::downgrade(&delivery);
    handler.react_to_input(move |_| {
        if let Some(delivery) = nested.upgrade() {
            delivery.dispatch_back_requested();
        }
        DispatchEventResult::default()
    });
    let _ = delivery.dispatch_input(ime());
    assert_eq!(
        handler.take_calls(),
        [
            snapshot(),
            HandlerCall::Input(ime()),
            HandlerCall::BackRequested
        ],
        "the Back raised inside the input followed it"
    );
    delivery.dispatch_close();
    delivery.dispatch_back_requested();
    assert_eq!(
        handler.take_calls(),
        [HandlerCall::Closed],
        "nothing after closed"
    );
}

#[test]
fn window_handler_obligation_table() {
    let rows: &[(&str, fn())] = &[
        (
            "a back request rides the window's FIFO",
            a_back_request_rides_the_windows_fifo,
        ),
        (
            "the run hook follows every run, an unwinding one too",
            the_run_hook_follows_every_run_an_unwinding_one_too,
        ),
        (
            "the run hook follows each run whatever it delivered",
            the_run_hook_follows_each_run_whatever_it_delivered,
        ),
        (
            "a revision a read published is announced at the owner's turn",
            a_revision_a_read_published_is_announced_at_the_owners_turn,
        ),
        (
            "a key's default waits for its answer",
            a_keys_default_waits_for_its_answer,
        ),
        (
            "an input is answered with its own result",
            an_input_is_answered_with_its_own_result,
        ),
        (
            "a failed frame counts and does not unwind",
            a_failed_frame_counts_and_does_not_unwind,
        ),
        (
            "the capability snapshot is the first input",
            the_capability_snapshot_is_the_first_input,
        ),
        (
            "a lift is answered outside a method alone",
            a_lift_is_answered_outside_a_method_alone,
        ),
        (
            "a panicking snapshot resumes after the input it precedes",
            a_panicking_snapshot_resumes_after_the_input_it_precedes,
        ),
        (
            "a capability change is ordered with the input",
            a_capability_change_is_ordered_with_the_input,
        ),
        (
            "the devices present follow the events of their registry",
            the_devices_present_follow_the_events_of_their_registry,
        ),
        (
            "a panic on a device's event keeps what is present",
            a_panic_on_a_devices_event_keeps_what_is_present,
        ),
        (
            "a change of what is available keeps the devices",
            a_change_of_what_is_available_keeps_the_devices,
        ),
        (
            "the last capabilities heard are the current ones",
            the_last_capabilities_heard_are_the_current_ones,
        ),
        (
            "the work of a host waits for the running method",
            the_work_of_a_host_waits_for_the_running_method,
        ),
        (
            "a native view's report waits for the running method",
            a_native_views_report_waits_for_the_running_method,
        ),
        (
            "a delivery raised inside a method waits for it",
            a_delivery_raised_inside_a_method_waits_for_it,
        ),
        (
            "a panicking method keeps the queue and its payload",
            a_panicking_method_keeps_the_queue_and_its_payload,
        ),
        (
            "a close request is the handler's to decide",
            a_close_request_is_the_handlers_to_decide,
        ),
        (
            "closed is the last call and the window lets go",
            closed_is_the_last_call_and_the_window_lets_go,
        ),
        (
            "a frame counts when the handler runs",
            a_frame_counts_when_the_handler_runs,
        ),
        (
            "a keep before the settle keeps the native window once",
            a_keep_before_the_settle_keeps_the_native_window_once,
        ),
        (
            "a clear settles the native window after the release",
            a_clear_settles_the_native_window_after_the_release,
        ),
        (
            "a location request and back gesture ride the window's FIFO",
            a_location_request_and_back_gesture_ride_the_windows_fifo,
        ),
    ];
    let mut failures = Vec::new();
    for &(name, row) in rows {
        if let Err(payload) = catch_unwind(row) {
            failures.push(format!(
                "{name}: {}",
                flui_foundation::panic::payload_text(payload.as_ref()).unwrap_or("?")
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
