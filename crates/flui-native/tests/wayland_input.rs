//! The native Wayland host's input from a real compositor seat: a Weston on
//! an X server of the harness's own, whose X input the harness drives
//! through XTest, so the window hears what a compositor's `wl_pointer` and
//! `wl_keyboard` deliver, translated by Weston from an X server as it would
//! be from libinput.
//!
//! Its own harness: it starts Xvfb and a Weston on Weston's X11 backend with
//! the kiosk shell (every window fullscreen on the one output, so a position
//! on the output is one on the window) before anything connects, and names
//! that Weston for the process. The X server is reached by its name, never
//! through `DISPLAY`, so the Wayland host is the only one the process sees.
//! A run without Xvfb or Weston ends as
//! `flui_foundation::testing::capability` says.
//!
//! With `native-capture` (debug builds), the session's registry journal is
//! replayed and must equal what the window heard; `FLUI_NATIVE_RECORDING_BLESS`
//! writes it over the checked-in recording that `platform_it` replays.

fn main() {
    #[cfg(target_os = "linux")]
    cases::main();
}

#[cfg(target_os = "linux")]
#[path = "support/weston_x11.rs"]
mod weston_x11;

#[cfg(target_os = "linux")]
mod cases {
    use std::cell::Cell;
    use std::num::NonZeroU64;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use cursor_icon::CursorIcon;
    use flui_foundation::geometry::{Rect, Size};
    use flui_foundation::{DragSessionId, PopupId, UiRuntimeId};
    use flui_native::testing::keyboard_layout;
    use flui_native::testing::wayland::{
        cursor_report, last_input_serial, present, present_popup, run_for,
    };
    use flui_native::{HostWindow, Platform as _, WaylandPlatform};
    use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState};
    use flui_platform::input::pointer::{PointerButton, PointerEvent, PointerKind, ScrollUnit};
    use flui_platform::popup::{
        PlacementSide, PopupCommand, PopupEvent, PopupPage, PopupPlacement, PopupShow,
    };
    use flui_platform::transfer::data::{
        RepresentationDescriptor, TransferActions, TransferFormat, TransferPayload,
    };
    use flui_platform::transfer::drag::{
        DragSessionKey, OsDragEnd, OsDragRequest, OsDragTerms, ProcessNonce,
    };
    use flui_platform::{Availability, PlatformInput, WindowCommand, WindowExtent, WindowOptions};
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{
        BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
        MOTION_NOTIFY_EVENT,
    };
    use x11rb::protocol::xtest::ConnectionExt as _;

    use super::weston_x11::Session;

    /// The output's size, which the kiosk shell gives every window.
    const OUTPUT: (u16, u16) = (640, 480);
    /// The evdev keymap's `a`, as X numbers it (eight above the kernel's).
    const X_KEY_A: u8 = 38;

    pub(super) fn main() {
        // What the host reports of the compositor (its keymap, among them)
        // reaches the test's output.
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_writer(std::io::stderr)
            .try_init();
        let mut arguments = libtest_mimic::Arguments::from_args();
        // The trials share one Weston and its seat.
        arguments.test_threads = Some(1);
        let session = Arc::new(
            (!arguments.list)
                .then(|| Session::start("kiosk-shell.so", OUTPUT, "flui-wayland-input"))
                .flatten(),
        );
        let trial = |name: &'static str, case: fn(&Session)| {
            let session = Arc::clone(&session);
            libtest_mimic::Trial::test(name, move || {
                match session.as_ref() {
                    Some(session) => case(session),
                    None => eprintln!("skipped: no Xvfb or Weston to run against"),
                }
                Ok(())
            })
        };
        let trials = vec![
            trial("a_menu_a_key_opened_stays", a_menu_a_key_opened_stays),
            trial(
                "a_compositor_seat_reaches_the_window",
                a_compositor_seat_reaches_the_window,
            ),
            trial(
                "a_drag_the_compositor_ignores_ends_cancelled",
                a_drag_the_compositor_ignores_ends_cancelled,
            ),
            trial(
                "a_handlers_panic_leaves_the_rest_of_the_turn_delivered",
                a_handlers_panic_leaves_the_rest_of_the_turn_delivered,
            ),
            trial(
                "a_second_layout_callback_replaces_the_first",
                a_second_layout_callback_replaces_the_first,
            ),
            trial(
                "a_focused_window_holds_the_pointer_as_it_asks",
                a_focused_window_holds_the_pointer_as_it_asks,
            ),
        ];
        libtest_mimic::run(&arguments, trials).exit();
    }

    /// Turn the loop until `done` holds over what the handler heard,
    /// drawing each frame the window asks for, bounded at 10 s.
    fn turn_until(
        platform: &WaylandPlatform,
        window: &Rc<dyn HostWindow>,
        handler: &RecordingWindowHandler,
        what: &str,
        done: impl Fn(&[HandlerCall]) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            run_for(platform, Duration::from_millis(20)).expect("the loop turns");
            window
                .surface_target()
                .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
            let _ = present(window.as_ref());
            if done(&handler.calls()) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; heard {:?}",
                handler.inputs()
            );
        }
    }

    /// The pointer events the handler heard.
    fn pointer_events(handler: &RecordingWindowHandler) -> Vec<PointerEvent> {
        handler
            .inputs()
            .into_iter()
            .filter_map(|input| match input {
                PlatformInput::Pointer(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    /// Weston's seat reaches the window: its capability snapshot first, then
    /// the cursor's enter, move, press and release, a wheel notch as one
    /// step in detents, and a key under the compositor's keymap.
    fn a_compositor_seat_reaches_the_window(session: &Session) {
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        let recorder = flui_native::journal::recorder::Recorder::start(
            flui_native::journal::codec::Backend::Wayland,
        );
        let platform = WaylandPlatform::try_new().expect("the harness's Weston answers");
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().title("input"),
                Rc::clone(&handler) as _,
            )
            .expect("a Wayland window opens");
        turn_until(
            &platform,
            &window,
            &handler,
            "the window on the output",
            |_| window.state().visible && window.state().focus.is_focused(),
        );

        let Some(PlatformInput::Capabilities(capabilities)) = handler.inputs().into_iter().next()
        else {
            panic!(
                "the snapshot is the handler's first input: {:?}",
                handler.inputs()
            );
        };
        assert_eq!(capabilities.precise_scroll(), Availability::Native);

        let screen = session.screen();
        let (x, root, origin) = (&screen.connection, screen.root, screen.origin);
        let fake = |kind: u8, detail: u8, at: Option<(i16, i16)>| {
            let (px, py) = at.unwrap_or((0, 0));
            x.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, root, px, py, 0)
                .expect("request");
            x.flush().expect("flush");
        };
        let at = |dx: i16, dy: i16| Some((origin.0 + dx, origin.1 + dy));
        fake(MOTION_NOTIFY_EVENT, 0, at(100, 120));
        turn_until(&platform, &window, &handler, "the cursor's move", |_| {
            pointer_events(&handler)
                .iter()
                .any(|event| matches!(event, PointerEvent::Move(_)))
        });
        // The keyboard entering the window is the first input an activation
        // token may name; each click and key names a later serial.
        let focused = last_input_serial(&platform).expect("the keyboard entered the window");
        fake(BUTTON_PRESS_EVENT, 1, None);
        fake(BUTTON_RELEASE_EVENT, 1, None);
        turn_until(&platform, &window, &handler, "the click", |_| {
            pointer_events(&handler)
                .iter()
                .any(|event| matches!(event, PointerEvent::Up(_)))
        });
        let clicked = last_input_serial(&platform).expect("the click is input");
        assert!(
            clicked > focused,
            "the click's serial {clicked} after {focused}"
        );
        // Button 4 is the wheel turned away from the user: toward earlier
        // content.
        fake(BUTTON_PRESS_EVENT, 4, None);
        fake(BUTTON_RELEASE_EVENT, 4, None);
        turn_until(&platform, &window, &handler, "the wheel", |_| {
            pointer_events(&handler)
                .iter()
                .any(|event| matches!(event, PointerEvent::Scroll(_)))
        });
        // The capture journals the seats' registry as the session goes.
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        assert!(
            recorder
                .journals()
                .snapshot()
                .first()
                .is_some_and(|recording| !recording.rows.is_empty()),
            "the seats' registry is journalled"
        );
        fake(KEY_PRESS_EVENT, X_KEY_A, None);
        fake(KEY_RELEASE_EVENT, X_KEY_A, None);
        turn_until(&platform, &window, &handler, "the key", |calls| {
            calls.iter().any(|call| {
                matches!(call, HandlerCall::Input(PlatformInput::Keyboard(key)) if key.state == KeyState::Up)
            })
        });
        let keyed = last_input_serial(&platform).expect("the key is input");
        assert!(
            keyed > clicked,
            "the key's serial {keyed} after the click's {clicked}"
        );

        let pointer = pointer_events(&handler);
        let enter = pointer
            .iter()
            .position(|event| matches!(event, PointerEvent::Enter(signal) if signal.pointer.kind == PointerKind::Mouse))
            .expect("the cursor entered");
        let down = pointer
            .iter()
            .find_map(|event| match event {
                PointerEvent::Down(press) => Some(press),
                _ => None,
            })
            .expect("a press");
        assert_eq!(down.button(), PointerButton::PRIMARY);
        let position = down.sample.position.get();
        assert_eq!(
            (position.x, position.y),
            (100.0, 120.0),
            "where the cursor was put"
        );
        assert!(
            pointer
                .iter()
                .position(|event| matches!(event, PointerEvent::Down(_)))
                > Some(enter),
            "the press follows the enter"
        );
        assert!(pointer.iter().any(
            |event| matches!(event, PointerEvent::Up(up) if up.button() == PointerButton::PRIMARY)
        ));
        let scroll = pointer
            .iter()
            .find_map(|event| match event {
                PointerEvent::Scroll(scroll) => Some(scroll),
                _ => None,
            })
            .expect("a scroll");
        assert_eq!(scroll.delta.unit(), ScrollUnit::Detents);
        assert_eq!(
            (scroll.delta.x(), scroll.delta.y()),
            (0.0, -1.0),
            "one notch toward earlier content"
        );
        assert_eq!(scroll.phase, None, "a wheel has no phases");

        let keys: Vec<_> = handler
            .inputs()
            .into_iter()
            .filter_map(|input| match input {
                PlatformInput::Keyboard(key) => Some(key),
                _ => None,
            })
            .collect();
        assert_eq!(
            keys.iter()
                .map(|key| (key.state, key.key.clone(), key.code))
                .collect::<Vec<_>>(),
            [
                (
                    KeyState::Down(KeyPress::First),
                    Key::character("a"),
                    Code::KeyA
                ),
                (KeyState::Up, Key::character("a"), Code::KeyA),
            ]
        );
        // A keymap may name no layout (Weston's X11 backend on CI's Xvfb
        // sends none): the key above is what the keymap is checked by.
        eprintln!("keyboard layout: {:?}", keyboard_layout::current(&platform));
        // The cursor shows over the window: by `cursor-shape` where the
        // compositor has it, from the cursor theme where it has not (Weston
        // 13).
        window
            .set_cursor(&flui_platform::Cursor::Icon(CursorIcon::Pointer))
            .expect("the window shows a cursor");
        run_for(&platform, Duration::from_millis(20)).expect("the loop turns");
        let shown = cursor_report(&platform).expect("a cursor was shown");
        assert!(
            shown.name == "4" || shown.scale >= 1,
            "the pointer cursor, by shape (4) or from the theme: {shown:?}"
        );
        eprintln!("cursor: {shown:?}");
        // An application's image is a buffer on the cursor surface, at the
        // window's scale; a hidden cursor is no surface.
        let image = flui_platform::CursorImage::try_new(16, 16, (2, 3), vec![0xff; 16 * 16 * 4])
            .expect("a 16x16 image");
        for (cursor, name) in [
            (flui_platform::Cursor::Image(image), "image"),
            (flui_platform::Cursor::Hidden, "hidden"),
        ] {
            window
                .set_cursor(&cursor)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            run_for(&platform, Duration::from_millis(20)).expect("the loop turns");
            let shown = cursor_report(&platform).expect("a cursor was shown");
            assert_eq!(shown.name, name, "{shown:?}");
        }

        #[cfg(all(debug_assertions, feature = "native-capture"))]
        hold_recording(recorder, &pointer);
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(50)).expect("the loop turns");
    }

    /// Weston gives the seat to a menu for the serial of the newest event of a key alone: one opened
    /// while the key is held and one as it was let go both stay. The first takes the focus from the
    /// window, so the release of its key, which comes after it went, is of no press.
    ///
    /// Red-check: grab with the serial of the key-down after its release.
    /// ```diff linux
    /// src/input/presses.rs
    /// -*known = named;
    /// ```
    fn a_menu_a_key_opened_stays(session: &Session) {
        let platform = WaylandPlatform::try_new().expect("the harness's Weston answers");
        let handler = RecordingWindowHandler::new();
        let options = WindowOptions::default().title("a menu of the keyboard");
        let window = (platform.open_window(options, Rc::clone(&handler) as _))
            .expect("a Wayland window opens");
        let turn = |what: &str, done: &dyn Fn(&[HandlerCall]) -> bool| {
            turn_until(&platform, &window, &handler, what, done);
        };
        turn("the window on the output", &|_| {
            window.state().visible && window.state().focus.is_focused()
        });
        let screen = session.screen();
        let key = |kind: u8| {
            (screen.connection)
                .xtest_fake_input(kind, X_KEY_A, x11rb::CURRENT_TIME, screen.root, 0, 0, 0)
                .expect("request");
            screen.connection.flush().expect("flush");
        };
        let changes = [KEY_PRESS_EVENT, KEY_RELEASE_EVENT];
        for (id, changes) in [(1_u64, &changes[..1]), (2, &changes[..])] {
            handler.take_calls();
            for change in changes {
                key(*change);
            }
            let of_the_key = |calls: &[HandlerCall]| {
                let presses = calls.iter().filter_map(|call| match call {
                    HandlerCall::Input(PlatformInput::Keyboard(key)) => key.press(),
                    _ => None,
                });
                presses.collect::<Vec<_>>()
            };
            turn("the key", &|calls| of_the_key(calls).len() == changes.len());
            let press = of_the_key(&handler.calls())[0];
            let popup = PopupId::from_wire(NonZeroU64::new(id).expect("from one"));
            let size = WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent");
            let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
            let page = PopupPage::new(size, anchor, PopupPlacement::new(PlacementSide::Below));
            let show = PopupShow::new(popup, page).opened_by(press);
            let command = |command| {
                (window.admit_and_apply(WindowCommand::Popup(command))).expect("admitted");
            };
            command(PopupCommand::Show(Box::new(show)));
            let placed = |call: &HandlerCall| matches!(call, HandlerCall::Popup(on, PopupEvent::Placed { .. }) if *on == popup);
            turn("its place", &|calls| calls.iter().any(placed));
            assert!(present_popup(window.as_ref(), popup));
            run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
            let calls = handler.calls();
            let gone = |call: &HandlerCall| {
                matches!(call, HandlerCall::Popup(_, PopupEvent::Dismissed(_)))
            };
            assert!(!calls.iter().any(gone), "menu {id}: {calls:?}");
            command(PopupCommand::Close(popup));
            run_for(&platform, Duration::from_millis(50)).expect("the loop turns");
            if id == 1 {
                handler.take_calls();
                key(KEY_RELEASE_EVENT);
                let up = |call: &HandlerCall| matches!(call, HandlerCall::Input(PlatformInput::Keyboard(key)) if key.state == KeyState::Up);
                turn("the release", &|calls| calls.iter().any(up));
                assert_eq!(of_the_key(&handler.calls()), []);
            }
        }
    }

    /// A window with the keyboard holds the pointer as it asks, once the
    /// compositor carries the constraint out: confined, then locked, its
    /// motion arriving as raw motion and as no move, then let go.
    fn a_focused_window_holds_the_pointer_as_it_asks(session: &Session) {
        use flui_platform::{CursorGrab, WindowCommand};

        let platform = WaylandPlatform::try_new().expect("the harness's Weston answers");
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().title("grab"),
                Rc::clone(&handler) as _,
            )
            .expect("a Wayland window opens");
        turn_until(
            &platform,
            &window,
            &handler,
            "the window on the output",
            |_| window.state().visible && window.state().focus.is_focused(),
        );
        let screen = session.screen();
        let (x, root, origin) = (&screen.connection, screen.root, screen.origin);
        let move_to = |dx: i16, dy: i16| {
            x.xtest_fake_input(
                MOTION_NOTIFY_EVENT,
                0,
                x11rb::CURRENT_TIME,
                root,
                origin.0 + dx,
                origin.1 + dy,
                0,
            )
            .expect("request");
            x.flush().expect("flush");
        };
        move_to(100, 120);
        // Weston carries a constraint out on a surface the user last clicked.
        for kind in [BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT] {
            x.xtest_fake_input(kind, 1, x11rb::CURRENT_TIME, root, 0, 0, 0)
                .expect("request");
        }
        x.flush().expect("flush");
        turn_until(&platform, &window, &handler, "the click", |_| {
            pointer_events(&handler)
                .iter()
                .any(|event| matches!(event, PointerEvent::Up(_)))
        });
        assert!(
            window.state().capabilities.locks_cursor().is_available(),
            "Weston offers pointer constraints and relative motion"
        );
        for grab in [CursorGrab::Confined, CursorGrab::Locked] {
            window
                .admit_and_apply(WindowCommand::SetCursorGrab(grab))
                .unwrap_or_else(|error| panic!("{grab:?}: {error}"));
            turn_until(&platform, &window, &handler, "the grab", |_| {
                window.state().cursor_grab == grab
            });
        }
        let before = pointer_events(&handler).len();
        move_to(140, 150);
        turn_until(&platform, &window, &handler, "the raw motion", |_| {
            pointer_events(&handler)[before..]
                .iter()
                .any(|event| matches!(event, PointerEvent::RawMotion(_)))
        });
        assert!(
            !pointer_events(&handler)[before..]
                .iter()
                .any(|event| matches!(event, PointerEvent::Move(_))),
            "a locked pointer moves by no move"
        );
        window
            .admit_and_apply(WindowCommand::SetCursorGrab(CursorGrab::None))
            .expect("the window lets the pointer go");
        turn_until(&platform, &window, &handler, "the grab let go", |_| {
            window.state().cursor_grab == CursorGrab::None
        });

        // Held again, the pointer is let go of once the keyboard leaves: the
        // kiosk shell gives a second window the keyboard as it maps it.
        window
            .admit_and_apply(WindowCommand::SetCursorGrab(CursorGrab::Confined))
            .expect("the window confines the pointer again");
        turn_until(&platform, &window, &handler, "the grab again", |_| {
            window.state().cursor_grab == CursorGrab::Confined
        });
        let cover = platform
            .open_window(
                WindowOptions::default().title("taking the keyboard"),
                RecordingWindowHandler::new() as _,
            )
            .expect("a second window opens");
        turn_until(&platform, &cover, &handler, "the keyboard to leave", |_| {
            !window.state().focus.is_focused()
        });
        assert_eq!(
            window.state().cursor_grab,
            CursorGrab::None,
            "a window that lost the keyboard holds no pointer"
        );
        cover.close_for_cleanup();
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(50)).expect("the loop turns");
    }

    /// A second keyboard layout callback replaces the first, as on every
    /// host: the first is dropped at the registration.
    fn a_second_layout_callback_replaces_the_first(_: &Session) {
        let platform = WaylandPlatform::try_new().expect("the harness's Weston answers");
        let dropped = Rc::new(Cell::new(false));
        let guard = std::mem::DropGuard::new(Rc::clone(&dropped), |dropped| dropped.set(true));
        keyboard_layout::on_change(
            &platform,
            Box::new(move || {
                let _ = &guard;
            }),
        );
        assert!(!dropped.get(), "the first callback is kept until replaced");
        keyboard_layout::on_change(&platform, Box::new(|| {}));
        assert!(
            dropped.get(),
            "the first callback was kept beside the second"
        );
    }

    /// A key pressed and released in one batch reaches the loop in one turn.
    /// The window's handler panics at the press: the release, which the
    /// same turn took off the queue, is still delivered, and the press's
    /// panic leaves `run` after it, as on X11.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test catches the panic the loop raises after the turn"
    )]
    fn a_handlers_panic_leaves_the_rest_of_the_turn_delivered(session: &Session) {
        let platform = WaylandPlatform::try_new().expect("the harness's Weston answers");
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().title("panic"),
                Rc::clone(&handler) as _,
            )
            .expect("a Wayland window opens");
        turn_until(
            &platform,
            &window,
            &handler,
            "the window on the output",
            |_| window.state().visible && window.state().focus.is_focused(),
        );
        handler.react_to_input(|input| {
            if let PlatformInput::Keyboard(key) = &input {
                assert!(
                    !matches!(key.state, KeyState::Down(_)),
                    "the handler fails at the press"
                );
            }
            flui_platform::DispatchEventResult::default()
        });
        let screen = session.screen();
        let x = &screen.connection;
        for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            x.xtest_fake_input(kind, X_KEY_A, x11rb::CURRENT_TIME, screen.root, 0, 0, 0)
                .expect("request");
        }
        x.flush().expect("flush");
        let keys = || {
            handler
                .inputs()
                .into_iter()
                .filter_map(|input| match input {
                    PlatformInput::Keyboard(key) => Some(key.state),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut raised = 0;
        // The compositor may hand the release over in a later read than the
        // press; a release the panicking turn dropped never comes.
        while !keys().contains(&KeyState::Up) {
            let turned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_for(&platform, Duration::from_millis(20))
            }));
            if turned.is_err() {
                raised += 1;
            }
            assert!(
                Instant::now() < deadline,
                "the release never came: the press's panic dropped it"
            );
        }
        assert_eq!(raised, 1, "the press's panic left the loop once");
        assert_eq!(
            keys(),
            [KeyState::Down(KeyPress::First), KeyState::Up],
            "the press and its release each reached the handler once"
        );
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(50)).expect("the loop turns");
    }

    /// The registry's journal replays to exactly the pointer input the
    /// window heard, and is written over the checked-in recording when
    /// blessed.
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    fn hold_recording(recorder: flui_native::journal::recorder::Recorder, heard: &[PointerEvent]) {
        let recordings: Vec<_> = recorder
            .finish()
            .into_iter()
            .filter(|recording| {
                recording.header.stream == flui_native::journal::codec::Stream::Registry
            })
            .collect();
        let [recording] = recordings.as_slice() else {
            panic!("one registry, the seats': {}", recordings.len());
        };
        let pointers = |inputs: Vec<PlatformInput>| -> Vec<PointerEvent> {
            inputs
                .into_iter()
                .filter_map(|input| match input {
                    PlatformInput::Pointer(event) => Some(event),
                    _ => None,
                })
                .collect()
        };
        let replayed = pointers(recording.replay().expect("a registry's recording replays"));
        assert_eq!(
            replayed.as_slice(),
            heard,
            "the journal replays to what the window heard"
        );
        let mut out = Vec::new();
        recording.write(&mut out).expect("a recording writes");
        let read = flui_native::journal::codec::NativeRecording::read(out.as_slice())
            .expect("it reads back");
        assert_eq!(
            pointers(read.replay().expect("a registry's recording replays")),
            replayed,
            "the written recording replays alike"
        );
        if std::env::var_os("FLUI_NATIVE_RECORDING_BLESS").is_some() {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/native_recording/wayland_weston_mouse_wheel.jsonl"
            );
            std::fs::write(path, out).expect("the recording is written");
        }
    }

    /// A drag started under a press the compositor already saw released,
    /// before the window heard the release, ends cancelled: Weston cancels
    /// the source of a drag it refuses, and a compositor that says nothing
    /// has the session end as the release reaches the window.
    fn a_drag_the_compositor_ignores_ends_cancelled(session: &Session) {
        let platform = WaylandPlatform::try_new().expect("the harness's Weston answers");
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().title("drag"),
                Rc::clone(&handler) as _,
            )
            .expect("a Wayland window opens");
        turn_until(
            &platform,
            &window,
            &handler,
            "the window on the output",
            |_| window.state().visible && window.state().focus.is_focused(),
        );
        let screen = session.screen();
        let (x, root, origin) = (&screen.connection, screen.root, screen.origin);
        let fake = |kind: u8, detail: u8, at: Option<(i16, i16)>| {
            let (px, py) = at.unwrap_or((0, 0));
            x.xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, root, px, py, 0)
                .expect("request");
            x.flush().expect("flush");
        };
        fake(
            MOTION_NOTIFY_EVENT,
            0,
            Some((origin.0 + 200, origin.1 + 160)),
        );
        fake(BUTTON_PRESS_EVENT, 1, None);
        turn_until(&platform, &window, &handler, "the press", |_| {
            pointer_events(&handler)
                .iter()
                .any(|event| matches!(event, PointerEvent::Down(_)))
        });
        fake(BUTTON_RELEASE_EVENT, 1, None);
        // Weston reads the release from the X server while the window does
        // not turn, so it has the release before the start.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: Weston reads the X server's release and tells only the window, which must not turn"
        )]
        std::thread::sleep(Duration::from_millis(300));
        let ended = Rc::new(Cell::new(None));
        let drag = window
            .drag_source()
            .expect("a Wayland window starts sessions");
        drag.start(session_request(&ended))
            .expect("the window has heard no release yet");
        turn_until(&platform, &window, &handler, "the session to end", |_| {
            ended.get().is_some()
        });
        assert_eq!(ended.get(), Some(OsDragEnd::Cancelled));
        window.close_for_cleanup();
    }

    /// A session offering text, telling `ended` how it ended.
    fn session_request(ended: &Rc<Cell<Option<OsDragEnd>>>) -> OsDragRequest {
        let key = DragSessionKey::new(
            ProcessNonce::from_raw(NonZeroU64::new(0xF1A1).expect("non-zero")),
            UiRuntimeId::new_gen(
                3,
                flui_foundation::generation::Generation::FIRST
                    .next()
                    .expect("generation two"),
            ),
            DragSessionId::from_wire(NonZeroU64::new(7).expect("non-zero")),
        );
        let ended = Rc::clone(ended);
        let terms = OsDragTerms::try_new(
            key,
            vec![RepresentationDescriptor {
                format: TransferFormat::Text,
                declared_len: None,
            }],
            TransferActions::COPY,
        )
        .expect("one text representation under COPY");
        OsDragRequest::new(
            terms,
            None,
            Box::new(|_| Ok(TransferPayload::Text("dragged".to_owned()))),
            Box::new(move |end| ended.set(Some(end))),
        )
    }
}
