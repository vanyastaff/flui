//! The native X11 host on a real X server with a window manager: the window
//! against the window conformance checks of `flui-testing`, with the server's
//! own answers as the readback, and the loop's wakes, deadlines, closes and
//! exit.
//!
//! Its own harness: it starts an X server of its own (Xvfb) and a window
//! manager on it (openbox) before anything connects, so its windows are
//! managed the way a desktop manages them, and the server the rest of the
//! suite shares (`xvfb-run`, no window manager) is left alone. The X11 host
//! belongs to the thread that builds it, so each case builds its platform on
//! the harness's one thread.

#![allow(
    clippy::disallowed_methods,
    reason = "test code catches a panic to assert on it (ADR-0303 §5)"
)]
fn main() {
    #[cfg(target_os = "linux")]
    cases::main();
}

// The X11 host's input on the harness's server, through XTest.
#[cfg(target_os = "linux")]
mod x11_input;
// The menus of the X11 host's windows past their edge, through XTest.
#[cfg(target_os = "linux")]
mod x11_popups;
// The X11 host's window against the backend conformance table, through XTest.
#[cfg(target_os = "linux")]
mod x11_backend_conformance;
// When the server shows a window's frame, with a stand-in GPU driver.
#[cfg(target_os = "linux")]
mod x11_presented;
// A window carried from one run to the next.
#[cfg(target_os = "linux")]
#[path = "support/desktop_session.rs"]
mod desktop_session;
#[cfg(target_os = "linux")]
#[path = "support/placement.rs"]
mod placement;
#[cfg(target_os = "linux")]
#[path = "support/private_bus.rs"]
mod private_bus;
// The native recordings an input session captured are held against.
#[cfg(all(target_os = "linux", debug_assertions, feature = "native-capture"))]
mod native_recording;

#[cfg(target_os = "linux")]
mod cases {
    use flui_foundation::sync::CrossThreadMutex;
    use std::cell::{Cell, RefCell};
    use std::process::{Child, Command, Stdio};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use crate::desktop_session::SessionSaver;
    use crate::private_bus::PrivateBus;
    use flui_foundation::geometry::{Size, WindowMetrics};
    use flui_native::testing::app::{AppCall, AppLog, with_log};
    use flui_native::testing::portal::PortalParentRequest;
    use flui_native::testing::x11::run_for;
    use flui_native::{
        AppHandler, CurrentHost, HostStart, HostWindow, NativeExecutor, Platform as _, WhenRunning,
        WindowRequest, X11Platform,
    };
    use flui_platform::capability::{Bell, ForwardToken, WayBack};
    use flui_platform::{
        Attention, CloseDecision, CursorGrab, IconImage, NormalGeometry, PlatformWindow,
        WindowCommand, WindowHandler, WindowIcon, WindowMode, WindowOptions, WindowPlacement,
        WindowReveal,
    };
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_testing::window_conformance::{self, Readback, WindowFixture};
    use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};
    use raw_window_handle::{HandleError, HasWindowHandle as _, RawWindowHandle};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::sync::ConnectionExt as _;
    use x11rb::protocol::xproto::{
        AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureNotifyEvent,
        ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, GrabMode, GrabStatus,
        InputFocus, MapState, PropMode, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use super::placement::{self, Place};

    const CASES: &[(&str, fn())] = &[
        (
            "the_host_runs_its_io_on_the_runtime_it_is_handed",
            the_host_runs_its_io_on_the_runtime_it_is_handed,
        ),
        (
            "a_window_carries_the_application_id_it_was_started_with",
            a_window_carries_the_application_id_it_was_started_with,
        ),
        (
            "a_window_carries_its_icon_at_a_themes_sizes",
            a_window_carries_its_icon_at_a_themes_sizes,
        ),
        (
            "a_window_asks_for_attention_until_it_has_the_focus",
            a_window_asks_for_attention_until_it_has_the_focus,
        ),
        (
            "a_window_keeps_the_servers_screen_saver_off",
            a_window_keeps_the_servers_screen_saver_off,
        ),
        (
            "the_desktops_bell_is_the_servers",
            the_desktops_bell_is_the_servers,
        ),
        (
            "a_window_keeps_the_desktops_session_from_idling",
            a_window_keeps_the_desktops_session_from_idling,
        ),
        (
            "a_decorated_window_is_placed_and_measured_by_its_frame",
            a_decorated_window_is_placed_and_measured_by_its_frame,
        ),
        (
            "a_window_of_a_fixed_size_takes_the_size_it_is_asked_for",
            a_window_of_a_fixed_size_takes_the_size_it_is_asked_for,
        ),
        (
            "a_window_of_a_fixed_size_covers_the_screen_and_returns_to_it",
            a_window_of_a_fixed_size_covers_the_screen_and_returns_to_it,
        ),
        (
            "a_minimized_window_comes_back_in_the_mode_it_is_asked_for",
            a_minimized_window_comes_back_in_the_mode_it_is_asked_for,
        ),
        (
            "a_window_hidden_and_shown_keeps_its_mode_level_and_place",
            a_window_hidden_and_shown_keeps_its_mode_level_and_place,
        ),
        (
            "a_hidden_window_is_shown_as_it_was_asked_to_be",
            a_hidden_window_is_shown_as_it_was_asked_to_be,
        ),
        (
            "a_window_hidden_and_shown_in_one_turn_is_as_it_was_last_asked_to_be",
            a_window_hidden_and_shown_in_one_turn_is_as_it_was_last_asked_to_be,
        ),
        (
            "a_window_keeps_its_logical_size_as_the_scale_changes",
            a_window_keeps_its_logical_size_as_the_scale_changes,
        ),
        ("the_x11_window_conforms", the_x11_window_conforms),
        (
            "a_window_names_itself_to_a_portal_by_its_xid",
            a_window_names_itself_to_a_portal_by_its_xid,
        ),
        (
            "a_window_opened_in_a_mode_is_mapped_in_it",
            a_window_opened_in_a_mode_is_mapped_in_it,
        ),
        (
            "a_window_opens_where_the_last_run_left_it",
            a_window_opens_where_the_last_run_left_it,
        ),
        (
            "a_window_returns_to_the_size_and_the_place_it_was_last_asked_for",
            a_window_returns_to_the_size_and_the_place_it_was_last_asked_for,
        ),
        (
            "a_window_opened_maximized_with_no_place_is_remembered",
            a_window_opened_maximized_with_no_place_is_remembered,
        ),
        (
            "the_window_managers_close_asks_the_handler",
            the_window_managers_close_asks_the_handler,
        ),
        (
            "a_window_destroyed_by_another_client_closes_and_lets_go",
            a_window_destroyed_by_another_client_closes_and_lets_go,
        ),
        (
            "a_window_kept_past_its_close_is_unmapped_not_destroyed",
            a_window_kept_past_its_close_is_unmapped_not_destroyed,
        ),
        (
            "a_keep_the_handler_release_makes_is_honoured",
            a_keep_the_handler_release_makes_is_honoured,
        ),
        (
            "a_close_whose_handler_panics_still_releases_the_window",
            a_close_whose_handler_panics_still_releases_the_window,
        ),
        (
            "a_covered_window_reads_occluded_and_shown",
            a_covered_window_reads_occluded_and_shown,
        ),
        (
            "an_uncovered_window_is_asked_for_a_frame_that_draws_it_again",
            an_uncovered_window_is_asked_for_a_frame_that_draws_it_again,
        ),
        (
            "a_frame_asked_for_on_another_thread_wakes_the_loop",
            a_frame_asked_for_on_another_thread_wakes_the_loop,
        ),
        (
            "a_window_asked_for_on_another_thread_opens_on_the_loop",
            a_window_asked_for_on_another_thread_opens_on_the_loop,
        ),
        (
            "the_loop_ends_with_its_last_window",
            the_loop_ends_with_its_last_window,
        ),
        (
            "a_wake_deadline_no_frame_serviced_is_delivered_once",
            a_wake_deadline_no_frame_serviced_is_delivered_once,
        ),
        (
            "a_turn_deadline_gives_the_owner_a_turn_with_no_window",
            a_turn_deadline_gives_the_owner_a_turn_with_no_window,
        ),
        (
            "a_parked_exit_policy_panic_comes_out_ahead_of_a_later_one",
            a_parked_exit_policy_panic_comes_out_ahead_of_a_later_one,
        ),
        (
            "a_surface_targets_display_equals_the_platforms_connection",
            a_surface_targets_display_equals_the_platforms_connection,
        ),
        (
            "a_later_launch_while_no_window_is_shown_asks_to_reopen",
            a_later_launch_while_no_window_is_shown_asks_to_reopen,
        ),
        (
            "a_launch_told_to_run_beside_leaves_the_running_one_alone",
            a_launch_told_to_run_beside_leaves_the_running_one_alone,
        ),
        (
            "the_window_reopened_for_a_later_launch_comes_forward",
            the_window_reopened_for_a_later_launch_comes_forward,
        ),
        (
            "a_window_activated_for_a_choice_comes_forward_at_its_time",
            a_window_activated_for_a_choice_comes_forward_at_its_time,
        ),
        (
            "a_window_outlives_a_window_manager_that_was_killed",
            a_window_outlives_a_window_manager_that_was_killed,
        ),
        (
            "a_handler_in_the_turn_a_window_manager_dies_acts_without_it",
            a_handler_in_the_turn_a_window_manager_dies_acts_without_it,
        ),
        (
            "a_check_window_that_is_no_window_managers_is_refused",
            a_check_window_that_is_no_window_managers_is_refused,
        ),
        (
            "a_window_manager_without_ewmh_is_followed",
            a_window_manager_without_ewmh_is_followed,
        ),
        (
            "a_compositing_manager_that_goes_gives_the_covering_report_back",
            a_compositing_manager_that_goes_gives_the_covering_report_back,
        ),
        (
            "a_minimized_window_that_is_hidden_reads_hidden",
            a_minimized_window_that_is_hidden_reads_hidden,
        ),
        (
            "a_command_acts_on_the_window_as_it_is_now",
            a_command_acts_on_the_window_as_it_is_now,
        ),
        (
            "a_fullscreen_window_changes_mode_in_one_step",
            a_fullscreen_window_changes_mode_in_one_step,
        ),
        (
            "a_mode_change_another_client_overtakes_is_published_when_the_wait_ends",
            a_mode_change_another_client_overtakes_is_published_when_the_wait_ends,
        ),
        (
            "a_command_during_a_mode_wait_acts_on_the_mode_the_server_says",
            a_command_during_a_mode_wait_acts_on_the_mode_the_server_says,
        ),
        (
            "a_request_for_the_mode_the_window_is_in_publishes_nothing",
            a_request_for_the_mode_the_window_is_in_publishes_nothing,
        ),
        (
            "a_window_minimized_as_it_hears_its_show_stays_minimized",
            a_window_minimized_as_it_hears_its_show_stays_minimized,
        ),
        (
            "a_stream_of_events_leaves_the_frames_their_turns",
            a_stream_of_events_leaves_the_frames_their_turns,
        ),
        (
            "a_window_answers_the_window_managers_ping",
            a_window_answers_the_window_managers_ping,
        ),
        (
            "a_synchronised_resize_is_answered_after_its_frame",
            a_synchronised_resize_is_answered_after_its_frame,
        ),
        (
            "the_extended_counter_tells_the_answer_alone",
            the_extended_counter_tells_the_answer_alone,
        ),
        (
            "a_frame_handlers_panic_leaves_the_other_windows_their_frames",
            a_frame_handlers_panic_leaves_the_other_windows_their_frames,
        ),
    ];

    /// The harness's window manager, which a case that kills it starts again
    /// before it ends: the cases after it are managed too.
    static WINDOW_MANAGER: CrossThreadMutex<Option<Child>> = CrossThreadMutex::new(None);

    pub(super) fn main() {
        let mut arguments = libtest_mimic::Arguments::from_args();
        // One thread: an X11 platform belongs to the thread that builds it.
        arguments.test_threads = Some(1);
        let filtered_out = |name: &str| {
            arguments.filter.as_deref().is_some_and(|filter| {
                if arguments.exact {
                    name != filter
                } else {
                    !name.contains(filter)
                }
            })
        };
        // A listing, or a run with nothing to run, starts no server.
        let cases: Vec<(&str, fn())> = CASES
            .iter()
            .chain(crate::x11_input::CASES)
            .chain(crate::x11_popups::CASES)
            .chain(crate::x11_backend_conformance::CASES)
            .chain(crate::x11_presented::CASES)
            .copied()
            .chain(recording_cases())
            .collect();
        let session = (!arguments.list && cases.iter().any(|(name, _)| !filtered_out(name)))
            .then(Session::start);
        let trials = cases
            .into_iter()
            .map(|(name, case)| {
                libtest_mimic::Trial::test(name, move || {
                    case();
                    Ok(())
                })
            })
            .collect();
        let conclusion = libtest_mimic::run(&arguments, trials);
        drop(session);
        conclusion.exit();
    }

    /// The recordings an X11 session is held against are this harness's too,
    /// with their codec's contracts, in a build that captures.
    fn recording_cases() -> Vec<(&'static str, fn())> {
        // The list is the module's whole, so nothing it builds is unused
        // here; `platform_it` runs the rest.
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        return crate::native_recording::contracts()
            .into_iter()
            .filter(|(name, _)| name.contains("x11"))
            .collect();
        #[cfg(not(all(debug_assertions, feature = "native-capture")))]
        Vec::new()
    }

    /// An X server of the harness's own with a window manager on it, which
    /// `DISPLAY` names for the rest of the process, and a session bus of its
    /// own, which `DBUS_SESSION_BUS_ADDRESS` names (none when no `dbus-daemon`
    /// is installed).
    struct Session {
        server: Child,
        _bus: Option<PrivateBus>,
    }

    impl Session {
        /// Start Xvfb and openbox on it, and wait until the window manager
        /// has announced itself.
        fn start() -> Self {
            let (server, display) = Self::server();
            Self::finish(server, &display)
        }

        /// Start Xvfb on a display number no other server holds
        /// (`flui_platform::testing::xvfb`), with the screen the cases lay
        /// their windows out on.
        fn server() -> (Child, String) {
            flui_platform::testing::xvfb::start(|command| {
                command.args(["-screen", "0", "1280x1024x24"]);
            })
            .expect("Xvfb starts (apt-get install xvfb)")
        }

        fn finish(server: Child, display: &str) -> Self {
            let bus = PrivateBus::start();
            #[expect(
                unsafe_code,
                reason = "the environment is set before any thread exists"
            )]
            // SAFETY: the harness has started no thread yet; nothing else
            // reads or writes the environment while it is set.
            unsafe {
                std::env::set_var("DISPLAY", display);
                std::env::remove_var("WAYLAND_DISPLAY");
                // A locale whose compose table XKB has, for the dead keys
                // the input cases type; the table is X's, no locale need
                // be installed.
                std::env::set_var("LC_CTYPE", "en_US.UTF-8");
                match &bus {
                    Some(bus) => std::env::set_var("DBUS_SESSION_BUS_ADDRESS", bus.address()),
                    None => std::env::remove_var("DBUS_SESSION_BUS_ADDRESS"),
                }
            }
            start_window_manager();
            Self { server, _bus: bus }
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            kill_window_manager();
            let _ = self.server.kill();
            let _ = self.server.wait();
        }
    }

    /// Start openbox on the harness's server, and wait until it manages
    /// windows.
    fn start_window_manager() {
        let window_manager = Command::new("openbox")
            .arg("--sm-disable")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("openbox starts (apt-get install openbox)");
        *WINDOW_MANAGER.lock() = Some(window_manager);
        // The window manager is ready once it manages a window: a probe
        // window mapped now gets the `WM_STATE` only a window manager
        // sets.
        let connection = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let root = connection.setup().roots[0].root;
        let probe = connection.generate_id().expect("an id");
        connection
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                probe,
                root,
                0,
                0,
                10,
                10,
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new(),
            )
            .expect("request");
        let wm_state = atom(&connection, "WM_STATE");
        until("the window manager", || {
            // Mapped again until it is managed: a map before the window
            // manager redirected the root's maps is not one it hears of.
            let _ = connection.map_window(probe);
            let _ = connection.flush();
            std::thread::sleep(Duration::from_millis(20));
            connection
                .get_property(false, probe, wm_state, wm_state, 0, 2)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|reply| reply.value_len > 0)
        });
        connection.destroy_window(probe).expect("request");
        connection.flush().expect("flush");
    }

    /// Kill the harness's window manager, as a crash does: it says nothing on
    /// the root window as it goes, and the server destroys its windows.
    fn kill_window_manager() {
        let window_manager = WINDOW_MANAGER.lock().take();
        if let Some(mut window_manager) = window_manager {
            let _ = window_manager.kill();
            let _ = window_manager.wait();
        }
    }

    /// Starts the harness's window manager again as it drops, whatever the
    /// case that killed it found: the cases after it are managed too.
    struct StartedAgain;

    impl Drop for StartedAgain {
        fn drop(&mut self) {
            start_window_manager();
        }
    }

    /// The window the root's `_NET_SUPPORTING_WM_CHECK` names.
    fn check_window(server: &RustConnection) -> u32 {
        let root = server.setup().roots[0].root;
        server
            .get_property(
                false,
                root,
                atom(server, "_NET_SUPPORTING_WM_CHECK"),
                AtomEnum::WINDOW,
                0,
                1,
            )
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .and_then(|mut words| words.next())
            .expect("the window manager names its window")
    }

    /// Wait, bounded at 10 s, until `done` holds.
    pub(crate) fn until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(crate) fn atom(connection: &RustConnection, name: &str) -> u32 {
        connection
            .intern_atom(false, name.as_bytes())
            .expect("request")
            .reply()
            .expect("the atom")
            .atom
    }

    /// A connection that hears what clients ask of the window manager.
    fn watch_root() -> RustConnection {
        let (watcher, screen) = RustConnection::connect(None).expect("the X server answers");
        watcher
            .change_window_attributes(
                watcher.setup().roots[screen].root,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .expect("request")
            .check()
            .expect("the root's substructure notifies");
        watcher
    }

    /// The messages of `kind` the window manager was sent since the last look.
    fn asked_of_the_manager(
        watcher: &RustConnection,
        kind: u32,
    ) -> impl Iterator<Item = ClientMessageEvent> {
        std::iter::from_fn(|| watcher.poll_for_event().expect("the X server answers")).filter_map(
            move |event| match event {
                x11rb::protocol::Event::ClientMessage(message) if message.type_ == kind => {
                    Some(message)
                }
                _ => None,
            },
        )
    }

    /// The X id behind a window's surface target, as an embedder reads it.
    pub(crate) fn xid_of(window: &dyn HostWindow) -> u32 {
        let target = window.surface_target();
        let handle = target.window_handle().expect("an open window has a handle");
        match handle.as_raw() {
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            other => panic!("an X11 window hands out an XCB handle, not {other:?}"),
        }
    }

    /// The `_NET_WM_STATE` atoms of `xid` by name.
    fn state_names(server: &RustConnection, xid: u32) -> Vec<String> {
        let state = atom(server, "_NET_WM_STATE");
        let atoms: Vec<u32> = server
            .get_property(false, xid, state, AtomEnum::ATOM, 0, 64)
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .map_or_default(Iterator::collect);
        atoms
            .into_iter()
            .map(|atom| {
                let name = server
                    .get_atom_name(atom)
                    .expect("request")
                    .reply()
                    .expect("the name")
                    .name;
                String::from_utf8(name).expect("an atom name")
            })
            .collect()
    }

    /// Send the window manager's close (`WM_DELETE_WINDOW`) to `xid`.
    fn send_close(server: &RustConnection, xid: u32) {
        let protocols = atom(server, "WM_PROTOCOLS");
        let delete = atom(server, "WM_DELETE_WINDOW");
        server
            .send_event(
                false,
                xid,
                EventMask::NO_EVENT,
                ClientMessageEvent::new(32, xid, protocols, [delete, 0, 0, 0, 0]),
            )
            .expect("request");
        server.flush().expect("flush");
    }

    /// An X11 window for the conformance checks, read back on a connection of
    /// the test's own. Dropping it closes the window and settles, so a case
    /// that fails part way leaves no window for the next one.
    pub(crate) struct X11Fixture {
        pub(crate) platform: X11Platform,
        pub(crate) window: Rc<dyn HostWindow>,
        pub(crate) xid: u32,
        pub(crate) server: RustConnection,
        /// `_NET_SUPPORTED` as the window manager left it, put back as the
        /// fixture goes.
        supported: Option<Vec<u32>>,
        /// Windows of the test's own client, destroyed as the fixture goes.
        others: Vec<u32>,
    }

    impl X11Fixture {
        fn open(title: &str) -> Self {
            Self::open_with(title, RecordingWindowHandler::new())
        }

        /// A window delivering to `handler`.
        pub(crate) fn open_with(title: &str, handler: Rc<RecordingWindowHandler>) -> Self {
            Self::open_with_handler(title, handler)
        }

        /// A window delivering to any `handler`.
        pub(crate) fn open_with_handler(
            title: &str,
            handler: Rc<dyn flui_platform::WindowHandler>,
        ) -> Self {
            Self::open_with_options(
                WindowOptions::default().title(title).size(
                    flui_platform::WindowExtent::try_new(Size::new(400.0, 300.0))
                        .expect("an extent"),
                ),
                handler,
            )
        }

        /// A window opened with `options`, delivering to `handler`.
        pub(crate) fn open_with_options(
            options: WindowOptions,
            handler: Rc<dyn flui_platform::WindowHandler>,
        ) -> Self {
            let platform = X11Platform::try_new().expect("the X11 platform");
            Self::open_on(platform, options, handler)
        }

        /// A window of `platform` opened with `options`, delivering to
        /// `handler`.
        pub(crate) fn open_on(
            platform: X11Platform,
            options: WindowOptions,
            handler: Rc<dyn flui_platform::WindowHandler>,
        ) -> Self {
            let window = platform
                .open_window(options, handler)
                .expect("an X11 window opens");
            let xid = xid_of(window.as_ref());
            let server = RustConnection::connect(None)
                .expect("the X server answers")
                .0;
            let mut fixture = Self {
                platform,
                window,
                xid,
                server,
                supported: None,
                others: Vec::new(),
            };
            fixture.settle();
            fixture
        }

        pub(crate) fn root(&self) -> u32 {
            self.server.setup().roots[0].root
        }

        /// A window of the test's own client, mapped and managed by the
        /// window manager (it set `WM_STATE`), which the fixture destroys as it
        /// goes.
        pub(crate) fn open_other_window(&mut self) -> u32 {
            let server = &self.server;
            let other = server.generate_id().expect("an id");
            server
                .create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    other,
                    self.root(),
                    0,
                    0,
                    200,
                    150,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &CreateWindowAux::new(),
                )
                .expect("request");
            server.map_window(other).expect("request");
            server.flush().expect("flush");
            let wm_state = atom(server, "WM_STATE");
            until("the window manager to manage the other window", || {
                let managed = server
                    .get_property(false, other, wm_state, wm_state, 0, 2)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|reply| reply.value_len > 0);
                let viewable = server
                    .get_window_attributes(other)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|reply| reply.map_state == MapState::VIEWABLE);
                managed && viewable
            });
            self.others.push(other);
            self.settle();
            other
        }

        /// Whether a client other than the test's holds the pointer: the
        /// server refuses the test's own grab as already taken, and the test
        /// lets go of one it took at once.
        pub(crate) fn pointer_grabbed_elsewhere(&self) -> bool {
            let (other, _) = RustConnection::connect(None).expect("the X server answers");
            let status = other
                .grab_pointer(
                    false,
                    self.root(),
                    EventMask::NO_EVENT,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    x11rb::NONE,
                    x11rb::NONE,
                    x11rb::CURRENT_TIME,
                )
                .expect("request")
                .reply()
                .expect("the grab's answer")
                .status;
            status == GrabStatus::ALREADY_GRABBED
        }
    }

    impl WindowFixture for X11Fixture {
        fn window(&self) -> Rc<dyn PlatformWindow> {
            Rc::clone(&self.window) as Rc<dyn PlatformWindow>
        }

        fn readback(&self) -> Readback {
            let server = &self.server;
            let attributes = server
                .get_window_attributes(self.xid)
                .ok()
                .and_then(|cookie| cookie.reply().ok());
            let map_state = attributes.map(|reply| reply.map_state);
            let viewable = map_state == Some(MapState::VIEWABLE);
            // `WM_STATE`'s first word, as the window manager sets it: 3 is
            // iconic (ICCCM 4.1.3.1).
            let wm_state = atom(server, "WM_STATE");
            let iconic = server
                .get_property(false, self.xid, wm_state, wm_state, 0, 1)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| reply.value32()?.next())
                == Some(3);
            let geometry = server
                .get_geometry(self.xid)
                .ok()
                .and_then(|cookie| cookie.reply().ok());
            let metrics = geometry.filter(|_| viewable).and_then(|geometry| {
                WindowMetrics::try_new(
                    Size::new(i32::from(geometry.width), i32::from(geometry.height)),
                    flui_foundation::geometry::DevicePixelRatio::ONE,
                )
                .ok()
            });
            let focus = server
                .get_input_focus()
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map(|reply| reply.focus);
            let active_atom = atom(server, "_NET_ACTIVE_WINDOW");
            let active = server
                .get_property(false, self.root(), active_atom, AtomEnum::WINDOW, 0, 1)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| reply.value32()?.next());
            Readback {
                metrics,
                focused: focus == Some(self.xid),
                active: active == Some(self.xid),
                // Shown: mapped by the application, or unmapped by the
                // window manager that iconified it.
                visible: map_state.is_some_and(|state| state != MapState::UNMAPPED) || iconic,
                // X reports a covering only as an event.
                occluded: None,
                // X11 draws no material behind a window, and none is admitted.
                material: None,
            }
        }

        fn settle(&mut self) {
            // Until the snapshot stops moving: the window manager answers a
            // request with several events, and some after a while.
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut last = self.window.state().revision;
            let mut quiet_since = Instant::now();
            while Instant::now() < deadline {
                run_for(&self.platform, Duration::from_millis(30)).expect("the loop turns");
                let now = self.window.state().revision;
                if now == last {
                    if quiet_since.elapsed() >= Duration::from_millis(300) {
                        return;
                    }
                } else {
                    last = now;
                    quiet_since = Instant::now();
                }
            }
        }

        fn close(&mut self) {
            send_close(&self.server, self.xid);
            self.settle();
        }

        /// The window manager stops supporting fullscreen: the window
        /// revises what it honours, and the title stays honoured.
        fn revise_capabilities(&mut self) -> bool {
            let root = self.root();
            let supported_atom = atom(&self.server, "_NET_SUPPORTED");
            let fullscreen = atom(&self.server, "_NET_WM_STATE_FULLSCREEN");
            let supported: Vec<u32> = self
                .server
                .get_property(false, root, supported_atom, AtomEnum::ATOM, 0, 1024)
                .expect("request")
                .reply()
                .expect("the property")
                .value32()
                .map_or_default(Iterator::collect);
            let revised: Vec<u32> = supported
                .iter()
                .copied()
                .filter(|atom| *atom != fullscreen)
                .collect();
            self.server
                .change_property32(
                    PropMode::REPLACE,
                    root,
                    supported_atom,
                    AtomEnum::ATOM,
                    &revised,
                )
                .expect("request");
            self.server.flush().expect("flush");
            self.supported = Some(supported);
            self.settle();
            true
        }

        /// Two frames a stand-in driver puts into a window of its own, which
        /// is on the screen whatever the earlier checks did to the fixture's,
        /// then the frame request that says when the server showed the second.
        fn present_and_request_frame(&mut self) -> Option<flui_platform::FrameRequest> {
            let handler = RecordingWindowHandler::new();
            let window = self
                .platform
                .open_window(
                    WindowOptions::default().title("presenting"),
                    Rc::clone(&handler) as _,
                )
                .expect("an X11 window opens");
            run_for(&self.platform, Duration::from_millis(200)).expect("the loop turns");
            let driver = crate::x11_presented::StandInDriver::new(xid_of(window.as_ref()));
            let target = window.surface_target();
            for made in 0..2 {
                target.pre_present_notify(
                    Some(flui_testing::window_conformance::fixture_frame(made + 1)),
                    flui_platform::SwapChainStatistics::Presents(made),
                );
                driver.present(u32::try_from(made + 1).expect("a small number"));
            }
            handler.take_calls();
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut last = None;
            while Instant::now() < deadline
                && last
                    .is_none_or(|request: flui_platform::FrameRequest| request.presented.is_none())
            {
                window.request_redraw();
                run_for(&self.platform, Duration::from_millis(20)).expect("the loop turns");
                last = handler
                    .take_calls()
                    .into_iter()
                    .filter_map(|call| match call {
                        HandlerCall::FrameRequested(request) => Some(request),
                        _ => None,
                    })
                    .find(|request| request.presented.is_some())
                    .or(last);
            }
            window.close_for_cleanup();
            run_for(&self.platform, Duration::from_millis(100)).expect("the loop turns");
            last
        }

        /// An X11 window takes the chrome regions (ADR-0286 §10), as its input
        /// capabilities say.
        fn input_capabilities(&self) -> flui_platform::input::capabilities::InputCapabilities {
            flui_native::input::availability::x11(false)
        }

        fn has_native_surface(&self) -> bool {
            true
        }

        /// The server's answer to a grab of the test's own: one it refuses as
        /// already taken is the window's (no other client of the harness
        /// grabs). The server says that a client holds the pointer, not how,
        /// so a hold reads as `Confined`, the one the check asks of an X11
        /// window, which confines before it locks.
        fn held_grab(&self) -> Option<CursorGrab> {
            Some(if self.pointer_grabbed_elsewhere() {
                CursorGrab::Confined
            } else {
                CursorGrab::None
            })
        }

        /// A window of the test's own client takes the focus from the
        /// server (`SetInputFocus`), as a click on it would through the
        /// window manager.
        fn take_focus_away(&mut self) -> bool {
            let other = self.open_other_window();
            self.server
                .set_input_focus(InputFocus::PARENT, other, x11rb::CURRENT_TIME)
                .expect("request");
            self.server.flush().expect("flush");
            self.settle();
            true
        }
    }

    impl Drop for X11Fixture {
        fn drop(&mut self) {
            for other in std::mem::take(&mut self.others) {
                let _ = self.server.destroy_window(other);
            }
            if let Some(supported) = self.supported.take() {
                let root = self.root();
                let supported_atom = atom(&self.server, "_NET_SUPPORTED");
                let _ = self.server.change_property32(
                    PropMode::REPLACE,
                    root,
                    supported_atom,
                    AtomEnum::ATOM,
                    &supported,
                );
                let _ = self.server.flush();
            }
            self.window.close_for_cleanup();
            self.settle();
        }
    }

    /// A decorated window's outer rectangle is its frame's: the window
    /// manager places the frame where the window was asked to go, and the
    /// snapshot names that place and the frame's size, not the content's.
    fn a_decorated_window_is_placed_and_measured_by_its_frame() {
        let mut fixture = X11Fixture::open("framed");
        let extents_atom = atom(&fixture.server, "_NET_FRAME_EXTENTS");
        let extents: Vec<u32> = fixture
            .server
            .get_property(false, fixture.xid, extents_atom, AtomEnum::CARDINAL, 0, 4)
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .map_or_default(Iterator::collect);
        let [left, right, top, bottom] = extents[..] else {
            panic!("openbox frames a decorated window: {extents:?}");
        };
        assert!(left + right + top + bottom > 0, "a frame: {extents:?}");
        // A point of the display the window is on, which Xvfb lays out at
        // the root's origin at scale one.
        let asked = flui_platform::WindowPosition::try_new(
            fixture
                .window
                .state()
                .display
                .expect("an X11 window on a listed output names it"),
            flui_foundation::geometry::Point::new(120.0, 90.0),
        )
        .expect("a finite point");
        fixture
            .window
            .admit_and_apply(WindowCommand::SetPosition(asked))
            .expect("a window moves");
        fixture.settle();
        let content = fixture
            .server
            .translate_coordinates(fixture.xid, fixture.root(), 0, 0)
            .expect("request")
            .reply()
            .expect("the content's place");
        let as_f64 = |value: u32| f64::from(value);
        assert_eq!(
            (f64::from(content.dst_x), f64::from(content.dst_y)),
            (120.0 + as_f64(left), 90.0 + as_f64(top)),
            "the frame is where the window was asked to go"
        );
        let state = fixture.window.state();
        assert_eq!(state.outer.position(), Some(asked));
        assert_eq!(
            state.outer.size(),
            Size::new(400.0 + as_f64(left + right), 300.0 + as_f64(top + bottom)),
            "the outer size is the content's grown by the frame"
        );
        assert_eq!(state.content_size, Size::new(400.0, 300.0));
    }

    fn the_x11_window_conforms() {
        let mut fixture = X11Fixture::open("window conformance");
        window_conformance::assert_conforms(&mut fixture);
    }

    /// The platform's display connection answers the display every window
    /// target of the platform answers, and keeps answering it after the
    /// window closed, when the target answers nothing (ADR-0305 §2).
    fn a_surface_targets_display_equals_the_platforms_connection() {
        use raw_window_handle::HasDisplayHandle as _;

        let platform = X11Platform::try_new().expect("the X11 platform");
        let connection = platform.display_connection();
        let window = platform
            .open_window(
                WindowOptions::default().size(
                    flui_platform::WindowExtent::try_new(Size::new(64.0, 64.0)).expect("an extent"),
                ),
                RecordingWindowHandler::new(),
            )
            .expect("an X11 window opens");
        let target = window.surface_target();
        let display = connection
            .display_handle()
            .expect("the connection answers its display")
            .as_raw();
        assert_eq!(
            target
                .display_handle()
                .expect("an open window answers")
                .as_raw(),
            display,
            "the window's target is on the connection's display"
        );
        assert!(
            matches!(display, raw_window_handle::RawDisplayHandle::Xcb(_)),
            "an XCB display: {display:?}"
        );
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(50)).expect("the loop turns");
        assert!(matches!(
            target.display_handle(),
            Err(HandleError::Unavailable)
        ));
        assert_eq!(
            connection
                .display_handle()
                .expect("the connection outlives the window")
                .as_raw(),
            display
        );
    }

    /// A portal names an X11 window `x11:<XID>`, answered at once and holding
    /// nothing.
    fn a_window_names_itself_to_a_portal_by_its_xid() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let window = platform
            .open_window(WindowOptions::default(), RecordingWindowHandler::new())
            .expect("an X11 window opens");
        let xid = xid_of(window.as_ref());
        let mut request = PortalParentRequest::ask(window.as_ref());
        let parent = request.answer().expect("an X11 window answers at once");
        assert_eq!(parent.as_str(), format!("x11:{xid:x}"));
    }

    /// A window opens where the last run left it: at its size and place, in
    /// its mode, and out of maximized to the rectangle it had before.
    fn a_window_opens_where_the_last_run_left_it() {
        for left_in in [
            WindowMode::Normal,
            WindowMode::Maximized,
            WindowMode::Fullscreen,
        ] {
            let platform = X11Platform::try_new().expect("the X11 platform");
            let options = placement::first_run(&platform);
            let mut last = X11Fixture::open_on(platform, options, RecordingWindowHandler::new());
            let was = Place::of(&last.platform, &last.window.state());
            if left_in != WindowMode::Normal {
                last.window
                    .admit_and_apply(WindowCommand::SetMode(left_in))
                    .expect("openbox takes every mode");
                last.settle();
            }
            let left = last.window.state();
            assert_eq!(left.mode, left_in);
            let stored = placement::remember(&last.platform, &left);
            drop(last);

            let platform = X11Platform::try_new().expect("the X11 platform");
            let options = placement::next_run(&platform, &stored);
            let mut next = X11Fixture::open_on(platform, options, RecordingWindowHandler::new());
            let state = next.window.state();
            assert_eq!(state.mode, left_in, "opened in the mode it was left in");
            if left_in != WindowMode::Normal {
                Place::of(&next.platform, &state).assert_same(&was, "opened maximized");
                next.window
                    .admit_and_apply(WindowCommand::SetMode(WindowMode::Normal))
                    .expect("openbox takes every mode");
                next.settle();
            }
            let now = Place::of(&next.platform, &next.window.state());
            now.assert_same(&was, "in normal mode");
        }
    }

    /// A window resized, moved and maximized in one turn returns to the size
    /// and the place it was asked for, though it never was read there: the
    /// window manager answers after the last command. So does one resized
    /// while it is iconic.
    fn a_window_returns_to_the_size_and_the_place_it_was_last_asked_for() {
        let mut fixture = X11Fixture::open("returns to what was asked");
        let display = fixture
            .window
            .state()
            .display
            .expect("a window on a listed output names it");
        let asked = |width: f64, height: f64| {
            flui_platform::WindowExtent::try_new(Size::new(width, height)).expect("an extent")
        };
        let at = flui_platform::WindowPosition::try_new(
            display,
            flui_foundation::geometry::Point::new(140.0, 120.0),
        )
        .expect("a finite point");
        let returns_to = |fixture: &X11Fixture| {
            fixture
                .window
                .state()
                .normal_geometry
                .expect("a window away from normal mode returns somewhere")
        };

        for command in [
            WindowCommand::SetSize(asked(520.0, 340.0)),
            WindowCommand::SetPosition(at),
            WindowCommand::SetMode(WindowMode::Maximized),
        ] {
            fixture
                .window
                .admit_and_apply(command)
                .expect("openbox takes it");
        }
        fixture.settle();
        assert_eq!(fixture.window.state().mode, WindowMode::Maximized);
        let normal = returns_to(&fixture);
        assert_eq!(normal.content_size(), asked(520.0, 340.0));
        assert_eq!(normal.position(), Some(at));
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Normal))
            .expect("openbox takes every mode");
        fixture.settle();
        let state = fixture.window.state();
        assert_eq!(state.content_size, Size::new(520.0, 340.0));
        assert_eq!(state.outer.position(), Some(at));

        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Minimized))
            .expect("openbox takes every mode");
        fixture.settle();
        fixture
            .window
            .admit_and_apply(WindowCommand::SetSize(asked(360.0, 280.0)))
            .expect("openbox takes a size of an iconic window");
        fixture.settle();
        assert_eq!(fixture.window.state().mode, WindowMode::Minimized);
        assert_eq!(returns_to(&fixture).content_size(), asked(360.0, 280.0));
    }

    /// A window opened maximized with no place asked for has none to return
    /// to, and is remembered all the same: on the display it covers.
    fn a_window_opened_maximized_with_no_place_is_remembered() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let options = WindowOptions::default()
            .size(flui_platform::WindowExtent::try_new(Size::new(420.0, 300.0)).expect("an extent"))
            .mode(WindowMode::Maximized);
        let fixture = X11Fixture::open_on(platform, options, RecordingWindowHandler::new());
        let state = fixture.window.state();
        assert_eq!(state.mode, WindowMode::Maximized);
        let stored = placement::remember(&fixture.platform, &state);
        let next = placement::next_run(&fixture.platform, &stored);
        assert_eq!(next.mode, WindowMode::Maximized);
        assert_eq!(next.size, Size::new(420.0, 300.0));
        assert_eq!(
            next.position.map(flui_platform::WindowPosition::display),
            state.display,
            "on the display the window covers"
        );
    }

    /// A window opened maximized is mapped once `_NET_WM_STATE` holds the
    /// mode, so the window manager maps it maximized and it never shows in
    /// normal mode first.
    fn a_window_opened_in_a_mode_is_mapped_in_it() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let window = platform
            .open_window(
                WindowOptions::default()
                    .size(
                        flui_platform::WindowExtent::try_new(Size::new(320.0, 240.0))
                            .expect("an extent"),
                    )
                    .mode(WindowMode::Maximized)
                    .reveal(WindowReveal::AtOpen),
                RecordingWindowHandler::new(),
            )
            .expect("an X11 window opens");
        let xid = xid_of(window.as_ref());
        let names = state_names(&server, xid);
        assert!(
            names.contains(&"_NET_WM_STATE_MAXIMIZED_HORZ".to_owned())
                && names.contains(&"_NET_WM_STATE_MAXIMIZED_VERT".to_owned()),
            "the window manager reads the mode from the property: {names:?}"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        // The mode is in the properties at once; the window manager maps the
        // window in it.
        assert_eq!(window.state().mode, WindowMode::Maximized);
        while !window.state().visible {
            assert!(
                Instant::now() < deadline,
                "the window manager did not map the window: {:?}",
                window.state()
            );
            run_for(&platform, Duration::from_millis(20)).expect("the loop turns");
        }
        assert_eq!(
            window.state().mode,
            WindowMode::Maximized,
            "mapped maximized"
        );
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(50)).expect("the loop turns");
    }

    /// The window manager's close asks the handler: kept open when it says
    /// so, closed when it grants it, after which the window is gone from the
    /// server and its surface target hands out nothing.
    fn the_window_managers_close_asks_the_handler() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let handler = RecordingWindowHandler::new();
        let answers = Rc::new(RefCell::new(vec![
            CloseDecision::Close,
            CloseDecision::KeepOpen,
        ]));
        let answered = Rc::clone(&answers);
        handler.react_to_close_request(move || {
            answered.borrow_mut().pop().expect("an answer per request")
        });
        let window = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("an X11 window opens");
        let xid = xid_of(window.as_ref());
        let target = window.surface_target();
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");

        send_close(&server, xid);
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        assert_eq!(handler.count(&HandlerCall::CloseRequested), 1);
        assert_eq!(
            handler.count(&HandlerCall::Closed),
            0,
            "the handler kept it"
        );
        window
            .admit_and_apply(WindowCommand::SetTitle("kept".into()))
            .expect("a kept window takes commands");

        send_close(&server, xid);
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        assert_eq!(handler.count(&HandlerCall::CloseRequested), 2);
        assert_eq!(
            handler.count(&HandlerCall::Closed),
            1,
            "the handler granted it"
        );
        assert!(
            matches!(target.window_handle(), Err(HandleError::Unavailable)),
            "a closed window's target hands out no handle"
        );
        until("the X window to be destroyed", || {
            server
                .get_window_attributes(xid)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_none()
        });
    }

    /// A window another client destroys (as `xkill` does) closes: its handler
    /// hears `closed` once and is let go of, its surface target hands out no
    /// handle for the window that is gone, and a frame asked for it reaches
    /// nothing.
    fn a_window_destroyed_by_another_client_closes_and_lets_go() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("an X11 window opens");
        let xid = xid_of(window.as_ref());
        let target = window.surface_target();
        let requester = window.redraw_requester();
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");

        server.destroy_window(xid).expect("request");
        server.flush().expect("flush");
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");

        assert_eq!(handler.count(&HandlerCall::Closed), 1, "closed, once");
        assert_eq!(
            Rc::strong_count(&handler),
            1,
            "the window let go of its handler"
        );
        assert!(
            matches!(target.window_handle(), Err(HandleError::Unavailable)),
            "the target of a window the server destroyed hands out no handle"
        );
        handler.take_calls();
        requester.request_redraw();
        window.request_redraw();
        run_for(&platform, Duration::from_millis(100)).expect("the loop turns");
        assert!(
            handler.take_calls().is_empty(),
            "a destroyed window delivers nothing more"
        );
    }

    /// Asks its target to keep the native window when dropped: a renderer a
    /// window's handler owns, asking as the close lets go of the handler.
    struct KeepOnDrop(Arc<dyn flui_platform::SurfaceTarget>);

    impl Drop for KeepOnDrop {
        fn drop(&mut self) {
            self.0.keep_past_close();
        }
    }

    /// When a window's keep past the close is recorded.
    #[derive(Clone, Copy)]
    enum KeepAt {
        /// While the window is open, as `flui-app`'s raster host asks once a
        /// raster thread is wedged.
        Open,
        /// By the handler's own release, the latest a keep can come.
        HandlerRelease,
    }

    /// Close a window whose keep is recorded `at`, and check that it stays on
    /// the server, unmapped, while the application sees it closed: its
    /// handler let go of, its target handing out nothing.
    fn close_a_kept_window(at: KeepAt) {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("an X11 window opens");
        let xid = xid_of(window.as_ref());
        let target = window.surface_target();
        if let KeepAt::HandlerRelease = at {
            let keep = KeepOnDrop(window.surface_target());
            handler.react_to_close(move || {
                let _released_with_the_handler = &keep;
            });
        }
        let released = Rc::downgrade(&handler);
        drop(handler);
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        if let KeepAt::Open = at {
            target.keep_past_close();
        }

        window
            .admit_and_apply(WindowCommand::Close)
            .expect("the window closes");
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");

        assert!(
            released.upgrade().is_none(),
            "the close let go of the handler"
        );
        assert!(
            matches!(target.window_handle(), Err(HandleError::Unavailable)),
            "a kept window's target hands out no handle"
        );
        let attributes = server
            .get_window_attributes(xid)
            .expect("request")
            .reply()
            .expect("a kept window stays on the server");
        assert_eq!(
            attributes.map_state,
            MapState::UNMAPPED,
            "a kept window is unmapped"
        );
    }

    /// A window kept while it was open is unmapped, not destroyed, once it
    /// closes. Red-check: with `X11Window::retire` destroying the window
    /// whatever was recorded, the server no longer has the kept window.
    /// ```diff linux
    /// src/window/linux/x11/window.rs
    /// -NativeFate::Keep => xcb.unmap_window(xid).map(drop),
    /// +NativeFate::Keep => xcb.destroy_window(xid).map(drop),
    /// ```
    fn a_window_kept_past_its_close_is_unmapped_not_destroyed() {
        close_a_kept_window(KeepAt::Open);
    }

    /// A keep the handler's release makes is honoured: the fate settles after
    /// the release. Red-check: with `X11Window::retire` settling the fate
    /// before the release, the server no longer has the kept window.
    /// ```diff linux
    /// src/window/linux/x11/window.rs
    /// -let fate = retirement.settle();
    /// @@
    /// +let fate = retirement.settle();
    ///  self.delivery.clear_then(move || {
    /// ```
    fn a_keep_the_handler_release_makes_is_honoured() {
        close_a_kept_window(KeepAt::HandlerRelease);
    }

    /// A handler whose `closed` panics does not cut the close short: the panic
    /// reaches the caller, and the handler is still let go of and the X
    /// window destroyed. Red-check: with `X11Window::close` running its steps
    /// uncontained, the handler stays held and the server keeps the window.
    /// ```diff linux
    /// src/window/linux/x11/window.rs
    /// -failure.contain(|| self.delivery.dispatch_close());
    /// +self.delivery.dispatch_close();
    /// ```
    fn a_close_whose_handler_panics_still_releases_the_window() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("an X11 window opens");
        let xid = xid_of(window.as_ref());
        handler.react_to_close(|| panic!("a handler's `closed` panics"));
        let released = Rc::downgrade(&handler);
        drop(handler);
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");

        let closing = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            window
                .admit_and_apply(WindowCommand::Close)
                .expect("the window closes");
            run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        }));
        let Err(payload) = closing else {
            panic!("the handler's panic reaches the caller");
        };
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"a handler's `closed` panics"),
            "the panic that reaches the caller is the handler's"
        );
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");

        assert!(
            released.upgrade().is_none(),
            "the close let go of the handler despite its panic"
        );
        assert!(
            server
                .get_window_attributes(xid)
                .expect("request")
                .reply()
                .is_err(),
            "the close destroyed the X window despite the handler's panic"
        );
    }

    /// A window another client covers whole reads occluded and still shown,
    /// and reads unoccluded once the cover goes: the server's
    /// `VisibilityNotify`, not a guess from the mode.
    fn a_covered_window_reads_occluded_and_shown() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("an X11 window opens");
        let settle = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                run_for(&platform, Duration::from_millis(20)).expect("the loop turns");
            }
        };
        settle("the window shown and uncovered", &|| {
            let state = window.state();
            state.visible && !state.occluded
        });

        // Override-redirect, so the window manager neither frames nor places
        // it: it lies over the whole screen.
        let screen = &server.setup().roots[0];
        let cover = server.generate_id().expect("an id");
        server
            .create_window(
                screen.root_depth,
                cover,
                screen.root,
                0,
                0,
                screen.width_in_pixels,
                screen.height_in_pixels,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .background_pixel(screen.black_pixel),
            )
            .expect("request");
        server.map_window(cover).expect("request");
        server.flush().expect("flush");
        settle("the window covered", &|| window.state().occluded);
        assert!(window.state().visible, "a covered window is still shown");

        server.destroy_window(cover).expect("request");
        server.flush().expect("flush");
        settle("the window uncovered", &|| !window.state().occluded);
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(100)).expect("the loop turns");
    }

    /// What a window shows is lost on a server no compositing manager
    /// redirects windows for wherever the window is mapped or uncovered: each
    /// `Expose` asks for a frame whose request says so, so the handler draws
    /// the window again though nothing in it changed. A window revealed after
    /// its first frame takes one at its map, since that frame was drawn into a
    /// window the server did not show. A frame asked for otherwise says nothing
    /// was lost.
    fn an_uncovered_window_is_asked_for_a_frame_that_draws_it_again() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let server = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().reveal(WindowReveal::AfterFirstFrame),
                Rc::clone(&handler) as _,
            )
            .expect("an X11 window opens");
        let frames = || -> Vec<flui_platform::FrameRequest> {
            handler
                .take_calls()
                .into_iter()
                .filter_map(|call| match call {
                    HandlerCall::FrameRequested(request) => Some(request),
                    _ => None,
                })
                .collect()
        };
        let settle = |what: &str, done: &mut dyn FnMut() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                run_for(&platform, Duration::from_millis(20)).expect("the loop turns");
            }
        };
        // The first frame, drawn while the window waits to be shown.
        window.request_redraw();
        let mut unmapped = Vec::new();
        settle("the first frame", &mut || {
            unmapped.extend(frames());
            !unmapped.is_empty()
        });
        assert!(
            unmapped.iter().all(|request| !request.content_lost),
            "nothing is lost before the window is shown: {unmapped:?}"
        );
        let map_state = server
            .get_window_attributes(xid_of(window.as_ref()))
            .expect("request")
            .reply()
            .expect("the window's attributes")
            .map_state;
        assert_eq!(
            map_state,
            MapState::UNMAPPED,
            "nobody sees the window before its first frame"
        );

        window.reveal_after_first_frame();
        let mut mapped = Vec::new();
        settle("the frame the map asks for", &mut || {
            mapped.extend(frames());
            mapped.iter().any(|request| request.content_lost)
        });
        settle("the window shown and uncovered", &mut || {
            let state = window.state();
            state.visible && !state.occluded
        });
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        let _shown = frames();

        window.request_redraw();
        let mut asked = Vec::new();
        settle("the frame asked for", &mut || {
            asked.extend(frames());
            !asked.is_empty()
        });
        assert!(
            asked.iter().all(|request| !request.content_lost),
            "a frame asked for with nothing uncovered says nothing was lost: {asked:?}"
        );

        // Over the window's left half: a window covered whole reads occluded.
        let xid = xid_of(window.as_ref());
        let size = server
            .get_geometry(xid)
            .expect("request")
            .reply()
            .expect("the window's size");
        let screen = &server.setup().roots[0];
        let at = server
            .translate_coordinates(xid, screen.root, 0, 0)
            .expect("request")
            .reply()
            .expect("where the window is");
        let cover = server.generate_id().expect("an id");
        server
            .create_window(
                screen.root_depth,
                cover,
                screen.root,
                at.dst_x,
                at.dst_y,
                size.width / 2,
                size.height,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .background_pixel(screen.black_pixel),
            )
            .expect("request");
        server.map_window(cover).expect("request");
        server.destroy_window(cover).expect("request");
        server.flush().expect("flush");
        let mut uncovered = Vec::new();
        settle("the frame the uncovered part asks for", &mut || {
            uncovered.extend(frames());
            uncovered.iter().any(|request| request.content_lost)
        });
        window.close_for_cleanup();
        run_for(&platform, Duration::from_millis(100)).expect("the loop turns");
    }

    /// A frame asked for on another thread wakes a loop that waits with no
    /// deadline: the loop's doorbell, not a poll.
    fn a_frame_asked_for_on_another_thread_wakes_the_loop() {
        let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
        let framed = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&framed);
        let app = with_log(move |log, owner| {
            log.answer_deadline(None);
            let proxy = owner.proxy();
            let handler = RecordingWindowHandler::new();
            let window = owner
                .open_window(
                    WindowOptions::default().visible(false),
                    Rc::clone(&handler) as _,
                )?
                .try_ready()?;
            let quit = proxy.clone();
            handler.react_to_frame(move |_| {
                seen.store(true, Ordering::SeqCst);
                let _ = quit.request_quit();
            });
            let requester = window.redraw_requester();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                requester.request_redraw();
            });
            // The case fails rather than hangs if the frame never wakes it.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(10));
                let _ = proxy.request_quit();
            });
            // The window lives as long as the loop's table holds it.
            drop(window);
            Ok(())
        });
        let started = Instant::now();
        platform.run(app).expect("the loop runs");
        assert!(
            framed.load(Ordering::SeqCst),
            "the frame asked for on another thread never reached the handler"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the frame came only with the watchdog's quit"
        );
    }

    /// A window another thread asks for through the proxy opens on the
    /// loop's thread in its next turn, the requester hears its identity, and
    /// the loop keeps it as it keeps the windows its owner opens: it is drawn
    /// until the loop quits.
    fn a_window_asked_for_on_another_thread_opens_on_the_loop() {
        thread_local! {
            static OPENED: RefCell<Option<Rc<RecordingWindowHandler>>> =
                const { RefCell::new(None) };
        }
        let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
        let heard = Arc::new(flui_foundation::sync::CrossThreadMutex::new(None));
        let answer = Arc::clone(&heard);
        let app = with_log(move |log, owner| {
            log.answer_deadline(None);
            let proxy = owner.proxy();
            quit_after(proxy.clone(), Duration::from_secs(10));
            std::thread::spawn(move || {
                let request = WindowRequest::new(WindowOptions::default(), || {
                    let handler = RecordingWindowHandler::new();
                    OPENED.with(|opened| *opened.borrow_mut() = Some(Rc::clone(&handler)));
                    handler as Rc<dyn WindowHandler>
                });
                let opened = proxy
                    .open_window(request)
                    .expect("the loop takes the open")
                    .wait()
                    .map_err(|error| error.to_string());
                *answer.lock() = Some(opened);
                std::thread::sleep(Duration::from_millis(500));
                let _ = proxy.request_quit();
            });
            Ok(())
        });
        platform.run(app).expect("the loop runs");

        let opened = heard.lock().take();
        let id = opened
            .expect("the worker heard an answer")
            .expect("the window opened");
        let handler = OPENED
            .with(|opened| opened.borrow_mut().take())
            .expect("the factory ran on the loop's thread");
        assert!(
            handler
                .calls()
                .iter()
                .any(|call| matches!(call, HandlerCall::FrameRequested(_))),
            "window {id:?} lived to be drawn"
        );
    }

    /// Ask `proxy`'s loop to quit after `after`, so a case that would hang
    /// fails on its own assertions instead.
    fn quit_after(proxy: flui_native::PlatformProxy, after: Duration) {
        std::thread::spawn(move || {
            std::thread::sleep(after);
            let _ = proxy.request_quit();
        });
    }

    /// The window an application opens, a turn later, for the reopen a later
    /// launch asked of it while it held none comes forward when it is
    /// mapped: the host keeps the launch's activation for it, as Wayland's
    /// table keeps a forwarded token for the first window. Read from the root
    /// window, where the host sends `_NET_ACTIVE_WINDOW` and a client that
    /// selects substructure notifies hears it.
    fn the_window_reopened_for_a_later_launch_comes_forward() {
        const APP_ID: &str = "org.flui.X11WindowCases.Reopened";
        /// `_NET_ACTIVE_WINDOW`'s source indication for an application.
        const SOURCE_APPLICATION: u32 = 1;
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            eprintln!("skipped: no dbus-daemon for a session bus of the harness's own");
            return;
        }
        let watcher = watch_root();
        let active_window = atom(&watcher, "_NET_ACTIVE_WINDOW");

        let HostStart::Started(platform) = CurrentHost::X11
            .start_single(NativeExecutor::own(), &app_id(APP_ID), WhenRunning::HandOn)
            .expect("the X11 platform")
        else {
            panic!("the first launch owns the application's name");
        };
        let (later, forwarded) = std::sync::mpsc::channel();
        let log = AppLog::new();
        log.react(|call, owner| {
            if call != AppCall::Reopen {
                return;
            }
            // Opened a turn later, as the desktop runner opens its main
            // window for a reopen.
            let proxy = owner.proxy();
            std::thread::spawn(move || {
                let request = WindowRequest::new(WindowOptions::default(), || {
                    RecordingWindowHandler::new() as Rc<dyn WindowHandler>
                });
                let _ = proxy
                    .open_window(request)
                    .expect("the loop takes the open")
                    .wait();
                std::thread::sleep(Duration::from_millis(500));
                let _ = proxy.request_quit();
            });
        });
        log.bootstrap(move |owner| {
            quit_after(owner.proxy(), Duration::from_secs(10));
            std::thread::spawn(move || {
                let started = CurrentHost::X11.start_single(
                    NativeExecutor::own(),
                    &app_id(APP_ID),
                    WhenRunning::HandOn,
                );
                let _ = later.send(matches!(started, Ok(HostStart::Forwarded)));
            });
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        assert_eq!(
            forwarded.recv_timeout(Duration::from_secs(5)),
            Ok(true),
            "the later launch forwards to the first and ends"
        );
        assert_eq!(log.count(AppCall::Reopen), 1, "{:?}", log.calls());
        let activations = asked_of_the_manager(&watcher, active_window)
            .filter(|message| message.data.as_data32()[0] == SOURCE_APPLICATION)
            .count();
        assert_eq!(
            activations, 1,
            "the reopened window is brought forward once, as it is mapped"
        );
    }

    /// A window activated, or shown again, as the user chose something beside the
    /// clock comes forward at the time of that choice, once: a window manager that
    /// prevents focus stealing compares it with the user's last input.
    fn a_window_activated_for_a_choice_comes_forward_at_its_time() {
        const CHOSEN: u32 = 123_456;
        let watcher = watch_root();
        let active_window = atom(&watcher, "_NET_ACTIVE_WINDOW");
        let platform = CurrentHost::X11.start().expect("the X11 platform");
        let held: Rc<RefCell<Option<Rc<dyn HostWindow>>>> = Rc::default();
        let log = AppLog::new();
        log.bootstrap(move |owner| {
            quit_after(owner.proxy(), Duration::from_millis(500));
            let window = owner
                .open_window(WindowOptions::default(), RecordingWindowHandler::new())?
                .try_ready()?;
            let way_back = WayBack::default();
            owner.keep_way_back(way_back.clone());
            let until = web_time::Instant::now() + Duration::from_secs(10);
            way_back.may_come_forward(ForwardToken::X11Time(CHOSEN), until);
            for _ in 0..2 {
                WindowCommand::Activate
                    .admit_and_apply(&*window)
                    .expect("an X11 window takes the focus");
            }
            way_back.may_come_forward(ForwardToken::X11Time(CHOSEN + 1), until);
            for command in [WindowCommand::Hide, WindowCommand::Show] {
                (command.admit_and_apply(&*window)).expect("an X11 window hides and shows");
            }
            *held.borrow_mut() = Some(window);
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        let times: Vec<u32> = asked_of_the_manager(&watcher, active_window)
            .map(|message| message.data.as_data32()[1])
            .collect();
        assert_eq!(times, [CHOSEN, x11rb::CURRENT_TIME, CHOSEN + 1]);
    }

    /// An application that keeps one instance and shows no window (it holds
    /// one, hidden) is asked to reopen by a later launch, as a Dock click asks
    /// on macOS, and the host leaves the hidden window hidden: whether it is
    /// shown again is the application's to say. The later launch forwards
    /// and ends.
    fn a_later_launch_while_no_window_is_shown_asks_to_reopen() {
        const APP_ID: &str = "org.flui.X11WindowCases";
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            eprintln!("skipped: no dbus-daemon for a session bus of the harness's own");
            return;
        }
        let HostStart::Started(platform) = CurrentHost::X11
            .start_single(NativeExecutor::own(), &app_id(APP_ID), WhenRunning::HandOn)
            .expect("the X11 platform")
        else {
            panic!("the first launch owns the application's name");
        };
        let held: Rc<RefCell<Option<Rc<dyn HostWindow>>>> = Rc::default();
        let hidden_at_reopen = Rc::new(std::cell::Cell::new(None));
        let (later, forwarded) = std::sync::mpsc::channel();
        let log = AppLog::new();
        let window_slot = Rc::clone(&held);
        let seen = Rc::clone(&hidden_at_reopen);
        log.react(move |call, owner| {
            if call == AppCall::Reopen {
                let window = window_slot.borrow();
                seen.set(window.as_ref().map(|window| !window.state().visible));
                let _ = owner.proxy().request_quit();
            }
        });
        let window_slot = Rc::clone(&held);
        log.bootstrap(move |owner| {
            quit_after(owner.proxy(), Duration::from_secs(10));
            let window = owner
                .open_window(
                    WindowOptions::default().visible(false),
                    RecordingWindowHandler::new(),
                )?
                .try_ready()?;
            *window_slot.borrow_mut() = Some(window);
            std::thread::spawn(move || {
                let started = CurrentHost::X11.start_single(
                    NativeExecutor::own(),
                    &app_id(APP_ID),
                    WhenRunning::HandOn,
                );
                let _ = later.send(matches!(started, Ok(HostStart::Forwarded)));
            });
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        assert_eq!(
            forwarded.recv_timeout(Duration::from_secs(5)),
            Ok(true),
            "the later launch forwards to the first and ends"
        );
        assert_eq!(log.count(AppCall::Reopen), 1, "{:?}", log.calls());
        assert_eq!(
            hidden_at_reopen.get(),
            Some(true),
            "the hidden window stays hidden until the application shows it"
        );
    }

    /// A launch told to run beside the application's running instance starts its host and asks nothing of
    /// that instance, which still takes the next person's launch.
    fn a_launch_told_to_run_beside_leaves_the_running_one_alone() {
        const APP_ID: &str = "org.flui.X11WindowCases.Beside";
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            eprintln!("skipped: no dbus-daemon for a session bus of the harness's own");
            return;
        }
        let start =
            |when| CurrentHost::X11.start_single(NativeExecutor::own(), &app_id(APP_ID), when);
        // Alone, it holds the name as any other launch does.
        let Ok(HostStart::Started(platform)) = start(WhenRunning::RunBeside) else {
            panic!("the first launch starts");
        };
        let (later, came_to) = std::sync::mpsc::channel();
        let log = AppLog::new();
        log.react(|call, owner| {
            if call == AppCall::Reopen {
                let _ = owner.proxy().request_quit();
            }
        });
        log.bootstrap(move |owner| {
            quit_after(owner.proxy(), Duration::from_secs(10));
            std::thread::spawn(move || {
                let beside = matches!(start(WhenRunning::RunBeside), Ok(HostStart::Started(_)));
                let handed_on = matches!(start(WhenRunning::HandOn), Ok(HostStart::Forwarded));
                let _ = later.send((beside, handed_on));
            });
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        assert_eq!(
            came_to.recv_timeout(Duration::from_secs(5)),
            Ok((true, true)),
            "one runs beside the first, and the next is handed on to it"
        );
        assert_eq!(log.count(AppCall::Reopen), 1, "{:?}", log.calls());
    }

    /// The loop ends when its last window closes and the application lets
    /// it, and the application hears the quit last.
    fn the_loop_ends_with_its_last_window() {
        let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
        let log = AppLog::new();
        log.answer_exit(true);
        log.bootstrap(|owner| {
            quit_after(owner.proxy(), Duration::from_secs(10));
            let window = owner
                .open_window(WindowOptions::default(), RecordingWindowHandler::new())?
                .try_ready()?;
            window
                .admit_and_apply(WindowCommand::Close)
                .map_err(|refusal| format!("{refusal:?}"))?;
            Ok(())
        });
        let started = Instant::now();
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the loop ran on after its last window closed"
        );
        let calls = log.calls();
        assert!(calls.contains(&AppCall::ExitPolicy), "{calls:?}");
        assert_eq!(calls.last(), Some(&AppCall::Quit), "{calls:?}");
    }

    /// A turn deadline asked with no window open gives the owner a turn at
    /// its instant, within a second of it, and is asked a few times, not
    /// polled.
    fn a_turn_deadline_gives_the_owner_a_turn_with_no_window() {
        let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
        let log = AppLog::new();
        let due = Rc::new(std::cell::OnceCell::new());
        let answer = Rc::clone(&due);
        log.answer_turn_deadline_with(move || {
            Some(*answer.get_or_init(|| web_time::Instant::now() + Duration::from_millis(80)))
        });
        let turns = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = Rc::clone(&turns);
        let quit_at = Rc::clone(&due);
        log.bootstrap(move |owner| {
            // The run ends anyway after three seconds, so a loop that never
            // gives the turn fails the assertion below instead of hanging.
            quit_after(owner.proxy(), Duration::from_secs(3));
            let quit = owner.proxy();
            owner.on_wake(Box::new(move || {
                let now = web_time::Instant::now();
                seen.borrow_mut().push(now);
                if quit_at.get().is_some_and(|due| now >= *due) {
                    let _ = quit.request_quit();
                }
            }));
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        let due = *due.get().expect("the deadline was asked");
        assert!(
            turns
                .borrow()
                .iter()
                .any(|turn| *turn >= due && *turn < due + Duration::from_secs(1)),
            "the deadline gave the owner its turn: {:?}",
            turns.borrow()
        );
        let questions = log.count(AppCall::TurnDeadline);
        assert!(questions < 20, "asked {questions} times: polled");
    }

    /// A wake deadline whose frame no handler ran is delivered once, not on
    /// every turn: the loop waits for the next event instead of spinning.
    fn a_wake_deadline_no_frame_serviced_is_delivered_once() {
        let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
        let log = AppLog::new();
        // One instant, answered again on every turn.
        log.answer_deadline(Some(web_time::Instant::now() + Duration::from_millis(50)));
        // A hidden window, which no expose asks for a frame, whose handler
        // declines every frame, as one with nothing to draw with does.
        let handler = RecordingWindowHandler::new();
        let opened = Rc::clone(&handler);
        log.bootstrap(move |owner| {
            quit_after(owner.proxy(), Duration::from_millis(600));
            let _window = owner
                .open_window(WindowOptions::default().visible(false), opened)?
                .try_ready()?;
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        let questions = log.count(AppCall::WakeDeadline);
        assert!(
            questions < 20,
            "the loop spun on a deadline no frame serviced: asked {questions} times"
        );
        let frames = handler
            .calls()
            .iter()
            .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
            .count();
        assert_eq!(frames, 1, "the deadline asked for one frame");
    }

    /// An exit policy that opens a window and then panics is the run's first
    /// failure: the loop goes on for the window, a later handler (the wake
    /// deadline) panics and leaves the loop, and the policy's panic is the
    /// one that comes out of `run`.
    fn a_parked_exit_policy_panic_comes_out_ahead_of_a_later_one() {
        let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
        let log = AppLog::new();
        let kept = Rc::new(std::cell::RefCell::new(None));
        let failed = Rc::new(std::cell::Cell::new(false));
        log.bootstrap(|owner| {
            quit_after(owner.proxy(), Duration::from_secs(10));
            owner.request_exit_policy_reevaluation();
            Ok(())
        });
        log.react({
            let kept = Rc::clone(&kept);
            let failed = Rc::clone(&failed);
            move |call, owner| match call {
                AppCall::ExitPolicy => {
                    let window = owner
                        .open_window(
                            WindowOptions::default().visible(false),
                            RecordingWindowHandler::new(),
                        )
                        .expect("a window")
                        .try_ready()
                        .expect("at once");
                    *kept.borrow_mut() = Some(window);
                    failed.set(true);
                    panic!("the exit policy");
                }
                AppCall::WakeDeadline if failed.get() => panic!("a later handler"),
                _ => {}
            }
        });
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            platform.run(Rc::clone(&log) as Rc<dyn AppHandler>)
        }));
        drop(kept.borrow_mut().take());
        let payload = ran.expect_err("the run returned");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"the exit policy"));
        assert_eq!(log.count(AppCall::ExitPolicy), 1);
    }

    /// An application id parsed for the cases.
    fn app_id(id: &str) -> flui_foundation::AppId {
        flui_foundation::AppId::try_new(id).expect("a valid application id")
    }

    /// The pictures of `xid`'s `_NET_WM_ICON`, each as its side and its first
    /// pixel: straight alpha, the alpha in the top byte.
    fn icon_pictures(server: &RustConnection, xid: u32) -> Vec<(u32, u32)> {
        let property = server
            .get_property(
                false,
                xid,
                atom(server, "_NET_WM_ICON"),
                AtomEnum::CARDINAL,
                0,
                u32::MAX / 4,
            )
            .expect("request")
            .reply()
            .expect("the property");
        let words: Vec<u32> = property.value32().map_or_default(Iterator::collect);
        let mut rest = words.as_slice();
        let mut pictures = Vec::new();
        while let [width, height, pixels @ ..] = rest {
            assert_eq!(width, height, "an icon's picture is a square");
            let (picture, after) = pixels.split_at((width * height) as usize);
            pictures.push((*width, picture[0]));
            rest = after;
        }
        pictures
    }

    /// A window carries its icon at an icon theme's sizes from the moment a
    /// window manager sees it, takes another one, and has none of its own once
    /// told to show none, so its desktop entry's shows.
    fn a_window_carries_its_icon_at_a_themes_sizes() {
        const SIDES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
        let picture = |pixel: [u8; 4]| {
            WindowIcon::from(
                IconImage::try_new(512, pixel.repeat(512 * 512)).expect("a square of pixels"),
            )
        };
        let fixture = X11Fixture::open_with_options(
            WindowOptions::default()
                .title("an icon")
                .icon(Some(picture([255, 0, 0, 128]))),
            RecordingWindowHandler::new(),
        );
        let shown = || icon_pictures(&fixture.server, fixture.xid);
        assert_eq!(shown(), SIDES.map(|side| (side, 0x80ff_0000)));
        let change = |icon| {
            fixture
                .window
                .admit_and_apply(WindowCommand::SetIcon(icon))
                .expect("an X11 window takes an icon");
            // The change is sent with the loop's turn, on the host's own
            // connection.
            run_for(&fixture.platform, Duration::from_millis(20)).expect("the loop turns");
        };
        change(Some(picture([0, 0, 255, 255])));
        assert_eq!(shown(), SIDES.map(|side| (side, 0xff00_00ff)));

        change(None);
        // openbox writes a picture of its own, 48 pixels wide, on a window that
        // has none.
        let left = shown();
        assert!(
            left.is_empty() || left.iter().map(|(side, _)| *side).eq([48]),
            "the window's own icon is gone: {left:?}"
        );
    }

    /// A window without the focus is marked by its own hint (`WM_HINTS`,
    /// `UrgencyHint`) and in the window manager's state, until it takes the
    /// request back, has the focus or is hidden; one with the focus asks for
    /// nothing. The window manager is asked for its mark by name, since openbox
    /// makes it of the hint too, and a hidden window leaves it where the window
    /// manager reads it as the window is shown.
    ///
    /// Red-check: write one of the two marks, leave the hint once the window
    /// has the focus or is hidden, ask for the end of no mark but the window's
    /// own, or leave the mark out as a hidden window is shown.
    /// ```diff linux
    /// src/window/linux/x11/window/manager_hints.rs
    /// -self.send_state(StateAction::Add, mark, 0);
    /// ```
    /// ```diff linux
    /// src/window/linux/x11/window/manager_hints.rs
    /// -self.ask_attention(false);
    /// ```
    /// ```diff linux
    /// src/window/linux/x11/window/manager_hints.rs
    /// -self.record.borrow_mut().asks_attention = asks;
    /// +let asked = std::mem::replace(&mut self.record.borrow_mut().asks_attention, asks);
    /// @@
    /// -} else {
    /// -    self.send_state(StateAction::Remove, mark, 0);
    /// +} else if asked {
    /// +    self.send_state(StateAction::Remove, mark, 0);
    /// ```
    /// ```diff linux
    /// src/window/linux/x11/window/manager_hints.rs
    /// -self.map_with_attention(asks);
    /// ```
    fn a_window_asks_for_attention_until_it_has_the_focus() {
        const URGENCY: u32 = 1 << 8;
        /// `_NET_WM_STATE`'s actions.
        const REMOVE: u32 = 0;
        const ADD: u32 = 1;
        let mut fixture = X11Fixture::open("attention");
        let watcher = watch_root();
        let state = atom(&watcher, "_NET_WM_STATE");
        let mark = atom(&watcher, "_NET_WM_STATE_DEMANDS_ATTENTION");
        let marks = |fixture: &X11Fixture| {
            let hints = fixture
                .server
                .get_property(
                    false,
                    fixture.xid,
                    AtomEnum::WM_HINTS,
                    AtomEnum::WM_HINTS,
                    0,
                    9,
                )
                .expect("request")
                .reply()
                .expect("the hints");
            let flags = hints.value32().and_then(|mut words| words.next());
            let state = atom_names(&fixture.server, fixture.xid, "_NET_WM_STATE");
            (
                flags.is_some_and(|flags| flags & URGENCY != 0),
                state.contains(&"_NET_WM_STATE_DEMANDS_ATTENTION".to_owned()),
            )
        };
        let ask = |fixture: &X11Fixture, command| {
            fixture
                .window
                .admit_and_apply(command)
                .expect("a window manager marks windows");
        };
        // What the window asked the window manager to do with its mark, since the last call.
        let asked_for = || -> Vec<u32> {
            asked_of_the_manager(&watcher, state)
                .map(|message| message.data.as_data32())
                .filter(|data| data[1] == mark)
                .map(|data| data[0])
                .collect()
        };
        turn_until(&fixture, "the window's focus", || {
            fixture.window.state().focus.is_focused()
        });
        let until_seen = WindowCommand::RequestAttention(Some(Attention::UntilSeen));
        ask(&fixture, until_seen.clone());
        fixture.settle();
        assert_eq!(marks(&fixture), (false, false), "the user is in it");
        assert!(!asked_for().contains(&ADD), "the user is in it");

        fixture.take_focus_away();
        turn_until(&fixture, "the other window's focus", || {
            !fixture.window.state().focus.is_focused()
        });
        for (command, marked, asked) in [
            // The window manager may have marked it for a refused activation.
            (
                WindowCommand::RequestAttention(None),
                (false, false),
                REMOVE,
            ),
            (until_seen.clone(), (true, true), ADD),
            (
                WindowCommand::RequestAttention(None),
                (false, false),
                REMOVE,
            ),
            (until_seen.clone(), (true, true), ADD),
            (WindowCommand::Activate, (false, false), REMOVE),
        ] {
            let what = format!("the marks after {command:?}");
            ask(&fixture, command);
            turn_until(&fixture, &what, || marks(&fixture) == marked);
            assert_eq!(asked_for(), [asked], "{what}");
        }

        ask(&fixture, WindowCommand::Hide);
        fixture.settle();
        for (command, marked) in [
            (until_seen.clone(), (true, true)),
            (WindowCommand::RequestAttention(None), (false, false)),
            (until_seen, (true, true)),
            (WindowCommand::Hide, (false, false)),
        ] {
            let what = format!("the hidden window's marks after {command:?}");
            ask(&fixture, command);
            turn_until(&fixture, &what, || marks(&fixture) == marked);
        }

        // A window manager empties the state of a window it lets go of, and may do so after
        // the window wrote its mark there.
        ask(
            &fixture,
            WindowCommand::RequestAttention(Some(Attention::UntilSeen)),
        );
        turn_until(&fixture, "the hidden window's marks", || {
            marks(&fixture) == (true, true)
        });
        (fixture.server.delete_property(fixture.xid, state))
            .expect("request")
            .check()
            .expect("a state emptied");
        watcher
            .change_window_attributes(
                fixture.xid,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .expect("request")
            .check()
            .expect("the window's property notifies");
        ask(&fixture, WindowCommand::Show);
        let mut marked_when_taken = None;
        turn_until(&fixture, "the window manager to take the window", || {
            while let Some(event) = watcher.poll_for_event().expect("the X server answers") {
                let told = match event {
                    x11rb::protocol::Event::PropertyNotify(written) if written.atom == state => {
                        Some(true)
                    }
                    // openbox writes a state of its own once the window is in its frame.
                    x11rb::protocol::Event::ReparentNotify(taken)
                        if taken.window == fixture.xid && taken.parent != fixture.root() =>
                    {
                        Some(false)
                    }
                    _ => None,
                };
                marked_when_taken = marked_when_taken.or(told);
            }
            marked_when_taken.is_some()
        });
        assert_eq!(marked_when_taken, Some(true), "marked before it is mapped");
        // openbox flashes the frame of a marked window on a timer of 600 ms, and loses it where
        // the flash stops and starts again meanwhile (3.6.1, `frame_flash_start`): it would
        // fire on the frame of a window closed by then.
        turn_until(&fixture, "the shown window's focus", || {
            fixture.window.state().focus.is_focused()
        });
        run_for(&fixture.platform, Duration::from_millis(700)).expect("the loop turns");
    }

    /// A window of a host started with an application id carries it as both
    /// halves of `WM_CLASS` and as `_GTK_APPLICATION_ID`, which a desktop
    /// entry named by the id matches; a host started without one carries the
    /// executable's stem and claims no id. Either way the window says it takes
    /// the input focus (`WM_HINTS`) and names its process and the machine it
    /// runs on.
    fn a_window_carries_the_application_id_it_was_started_with() {
        let stem = std::env::current_exe()
            .expect("the test's executable")
            .file_stem()
            .expect("a file stem")
            .to_string_lossy()
            .into_owned();
        let notes = app_id("com.example.Notes");
        let cases = [
            (
                X11Platform::try_new_for(&notes),
                "com.example.Notes",
                Some("com.example.Notes"),
            ),
            (X11Platform::try_new(), stem.as_str(), None),
        ];
        for (platform, class, claimed) in cases {
            let fixture = X11Fixture::open_on(
                platform.expect("the X11 platform"),
                WindowOptions::default().title("identity"),
                RecordingWindowHandler::new(),
            );
            let read = |name: &str| {
                let property = match name {
                    "WM_CLASS" => u32::from(AtomEnum::WM_CLASS),
                    "WM_HINTS" => u32::from(AtomEnum::WM_HINTS),
                    other => atom(&fixture.server, other),
                };
                fixture
                    .server
                    .get_property(false, fixture.xid, property, AtomEnum::ANY, 0, 64)
                    .expect("request")
                    .reply()
                    .expect("the property")
            };
            assert_eq!(
                read("WM_CLASS").value,
                format!("{class}\0{class}\0").into_bytes(),
                "{class}: the instance and the class"
            );
            let gtk = read("_GTK_APPLICATION_ID");
            assert_eq!(
                (gtk.type_ != u32::from(AtomEnum::NONE)).then_some(gtk.value),
                claimed.map(|id| id.as_bytes().to_vec()),
                "{class}: the claimed application id"
            );
            let hints: Vec<u32> = read("WM_HINTS").value32().expect("32-bit hints").collect();
            assert_eq!(
                hints.get(..2),
                Some(&[1, 1][..]),
                "{class}: InputHint set, input True"
            );
            // The id, only from the initial PID namespace (a CI runner's),
            // where a window manager's id for the process is the same; a
            // WSL distribution or a container has a namespace of its own.
            let initial = std::fs::read_link("/proc/self/ns/pid")
                .is_ok_and(|link| link.as_os_str() == "pid:[4026531836]");
            let pid: Vec<u32> = read("_NET_WM_PID")
                .value32()
                .map_or_default(Iterator::collect);
            let expected = if initial {
                vec![std::process::id()]
            } else {
                Vec::new()
            };
            assert_eq!(pid, expected, "{class}: the process id");
            // EWMH: the machine the process runs on, beside its id.
            let machine = read("WM_CLIENT_MACHINE");
            let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
                .expect("the kernel names the host");
            assert_eq!(
                (machine.type_, machine.value),
                (u32::from(AtomEnum::STRING), host.trim().as_bytes().to_vec()),
                "{class}: the machine, as `uname` names it"
            );
        }
    }

    /// A host started on a runtime its creator lends runs its IO there (ADR-0327 §3): the
    /// input-method bus's task is the lent runtime's, and it ends when the platform is dropped.
    fn the_host_runs_its_io_on_the_runtime_it_is_handed() {
        let lent = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("lent-io")
            .enable_all()
            .build()
            .expect("a lent runtime");
        let metrics = lent.handle().metrics();
        assert_eq!(metrics.num_alive_tasks(), 0, "the lent runtime starts idle");

        let platform = flui_native::CurrentHost::X11
            .start_with(
                flui_native::NativeExecutor::from_tokio(lent.handle().clone()),
                None,
            )
            .expect("the X11 platform");
        assert!(
            metrics.num_alive_tasks() >= 1,
            "the host's input-method bus runs on the lent runtime"
        );

        drop(platform);
        let deadline = Instant::now() + Duration::from_secs(5);
        while metrics.num_alive_tasks() > 0 {
            assert!(
                Instant::now() < deadline,
                "the host's tasks end when the platform is dropped"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A window manager that is killed says nothing on the root window as it
    /// goes, and leaves what it wrote on the windows it managed: an iconic
    /// window keeps its `WM_STATE` and its `_NET_WM_STATE_HIDDEN` while the
    /// server maps it again. The window hears the window manager's own window
    /// go: it is in normal mode and shown, without a frame, honours nothing
    /// only a window manager carries out, and takes the focus from the
    /// server. A window manager that starts later is followed again.
    fn a_window_outlives_a_window_manager_that_was_killed() {
        use flui_platform::WindowCapability;
        const UNAVAILABLE: WindowCapability =
            WindowCapability::Absent(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE);

        let mut fixture = X11Fixture::open("orphaned");
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Minimized))
            .expect("a managed window minimizes");
        fixture.settle();
        let managed = fixture.window.state();
        assert_eq!(managed.mode, WindowMode::Minimized);
        assert_eq!(managed.capabilities.minimizes(), WindowCapability::Native);

        kill_window_manager();
        let started_again = StartedAgain;
        fixture.settle();
        let state = fixture.window.state();
        let wm_state = atom(&fixture.server, "WM_STATE");
        let left_on_the_window = fixture
            .server
            .get_property(false, fixture.xid, wm_state, wm_state, 0, 1)
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .and_then(|mut words| words.next());
        assert_eq!(
            left_on_the_window,
            Some(3),
            "the dead window manager's iconic WM_STATE is still on the window"
        );
        assert_eq!(state.mode, WindowMode::Normal, "nobody holds it iconic");
        assert!(state.visible, "the server mapped it again");
        assert_eq!(
            state.capabilities.minimizes(),
            UNAVAILABLE,
            "nobody minimizes it now"
        );
        assert_eq!(
            state.outer.size(),
            state.content_size,
            "the dead window manager's frame is gone"
        );
        fixture
            .window
            .admit_and_apply(WindowCommand::Activate)
            .expect("a window takes the focus without a window manager");
        fixture.settle();
        let focus = fixture
            .server
            .get_input_focus()
            .expect("request")
            .reply()
            .expect("the focus")
            .focus;
        assert_eq!(focus, fixture.xid, "the server focused the window");
        assert!(fixture.window.state().focus.is_focused());

        drop(started_again);
        fixture.settle();
        assert_eq!(
            fixture.window.state().capabilities.minimizes(),
            WindowCapability::Native,
            "the window manager that started is followed"
        );
    }

    /// A handler that runs in the turn that hears the window manager die acts
    /// without it. The turn hears the window manager's own window go, then a
    /// close request whose handler applies a maximize admitted while the
    /// window manager ran, then reads the window and asks it for the focus,
    /// all before the turn's read of what the window manager supports: the
    /// maximize is superseded, the state it reads honours nothing only a
    /// window manager carries out, and the focus is taken from the server,
    /// not asked of the window manager that is gone.
    fn a_handler_in_the_turn_a_window_manager_dies_acts_without_it() {
        use flui_platform::WindowCapability;
        const UNAVAILABLE: WindowCapability =
            WindowCapability::Absent(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE);
        use x11rb::protocol::xproto::InputFocus;

        let handler = RecordingWindowHandler::new();
        let mut fixture = X11Fixture::open_with("bereaved", Rc::clone(&handler));
        let managed = fixture.window.state().capabilities;
        assert_eq!(managed.minimizes(), WindowCapability::Native);
        // Admitted while the window manager runs, applied in the turn that
        // hears it go, before anything reads the window.
        let maximize = WindowCommand::SetMode(WindowMode::Maximized)
            .admit(&managed)
            .expect("the window manager maximizes");
        let maximized = Rc::new(RefCell::new(None));
        let read = Rc::new(std::cell::Cell::new(None));
        let window = Rc::downgrade(&fixture.window);
        handler.react_to_close_request({
            let read = Rc::clone(&read);
            let maximized = Rc::clone(&maximized);
            let maximize = RefCell::new(Some(maximize));
            move || {
                if let Some(window) = window.upgrade() {
                    if let Some(maximize) = maximize.borrow_mut().take() {
                        *maximized.borrow_mut() = Some(window.apply(maximize));
                    }
                    let state = window.state();
                    read.set(Some(state.capabilities.minimizes()));
                    let activate = WindowCommand::Activate
                        .admit(&state.capabilities)
                        .expect("a window takes the focus");
                    window.apply(activate).expect("the window takes the focus");
                }
                CloseDecision::KeepOpen
            }
        });

        let check = check_window(&fixture.server);
        kill_window_manager();
        let started_again = StartedAgain;
        let server = &fixture.server;
        until("the window manager's window to go", || {
            server
                .get_window_attributes(check)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_none()
        });
        // Nobody has the focus: a window that has it next took it.
        server
            .set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME)
            .expect("request");
        send_close(server, fixture.xid);
        // A round trip: the server has sent the window manager's end and the
        // close request before the loop turns, so one turn hears both.
        server
            .get_input_focus()
            .expect("request")
            .reply()
            .expect("the focus");

        fixture.settle();
        assert_eq!(handler.count(&HandlerCall::CloseRequested), 1);
        let maximized = maximized.borrow_mut().take();
        assert!(
            matches!(maximized, Some(Err(flui_platform::ApplyError::Superseded))),
            "a maximize admitted under the window manager is superseded once it went: {maximized:?}"
        );
        assert_eq!(
            read.get(),
            Some(UNAVAILABLE),
            "the handler read the window as nobody manages it"
        );
        let focus = fixture
            .server
            .get_input_focus()
            .expect("request")
            .reply()
            .expect("the focus")
            .focus;
        assert_eq!(focus, fixture.xid, "the server focused the window");
        drop(started_again);
        fixture.settle();
    }

    /// The root's `_NET_SUPPORTING_WM_CHECK` is any client's to write. Naming
    /// the root, or a window of the application's own that names itself in
    /// turn, it names no window manager that speaks EWMH: the window honours
    /// none of what `_NET_SUPPORTED` lists (the window manager still runs, as
    /// the owner of `WM_S0`), and the platform still hears the root's property
    /// changes (selecting the window's end on either would have replaced the
    /// events the platform hears of it), so it follows the window manager's
    /// list again once the property names it back.
    fn a_check_window_that_is_no_window_managers_is_refused() {
        use flui_platform::WindowCapability;
        const UNAVAILABLE: WindowCapability =
            WindowCapability::Absent(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE);

        let mut fixture = X11Fixture::open("checked");
        let root = fixture.root();
        let check = atom(&fixture.server, "_NET_SUPPORTING_WM_CHECK");
        let window_manager = check_window(&fixture.server);
        let name = |server: &RustConnection, on: u32, named: u32| {
            server
                .change_property32(PropMode::REPLACE, on, check, AtomEnum::WINDOW, &[named])
                .expect("request");
            server.flush().expect("flush");
        };
        // (case, the window the root names)
        let table = [
            ("the root", root),
            ("a window of the application's own", fixture.xid),
        ];
        for (case, named) in table {
            if named != root {
                name(&fixture.server, named, named);
            }
            name(&fixture.server, root, named);
            fixture.settle();
            assert_eq!(
                fixture.window.state().capabilities.enters_fullscreen(),
                UNAVAILABLE,
                "{case}: no window manager that lists fullscreen is named"
            );
            name(&fixture.server, root, window_manager);
            fixture.settle();
            assert_eq!(
                fixture.window.state().capabilities.enters_fullscreen(),
                WindowCapability::Native,
                "{case}: the root's property changes are still heard"
            );
            if named != root {
                fixture
                    .server
                    .delete_property(named, check)
                    .expect("request");
            }
        }
    }

    /// A window manager that speaks only ICCCM owns the screen's `WM_S0`
    /// selection, announces itself with `MANAGER` and publishes no
    /// `_NET_SUPPORTING_WM_CHECK` (twm, older and some tiling ones). It runs
    /// all the same: a window it iconifies (unmapped, `WM_STATE` iconic,
    /// ICCCM §4.1.4) reads minimized and shown, and `Show` maps it again. Once
    /// it goes, its selection window with it, what it wrote says nothing.
    fn a_window_manager_without_ewmh_is_followed() {
        use flui_platform::WindowCapability;
        const UNAVAILABLE: WindowCapability =
            WindowCapability::Absent(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE);

        kill_window_manager();
        let started_again = StartedAgain;
        let mut fixture = X11Fixture::open("iconified without EWMH");
        let root = fixture.root();
        let selection = atom(&fixture.server, "WM_S0");
        let wm_state = atom(&fixture.server, "WM_STATE");
        let owner = |server: &RustConnection| {
            server
                .get_selection_owner(selection)
                .expect("request")
                .reply()
                .expect("the owner")
                .owner
        };
        until("the killed window manager's selection to go", || {
            owner(&fixture.server) == x11rb::NONE
        });
        fixture.settle();
        assert_eq!(
            fixture.window.state().capabilities.minimizes(),
            UNAVAILABLE,
            "nobody iconifies the window"
        );

        let stand_in = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        let selection_window = stand_in.generate_id().expect("an id");
        stand_in
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                selection_window,
                root,
                -1,
                -1,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &CreateWindowAux::new(),
            )
            .expect("request");
        stand_in
            .set_selection_owner(selection_window, selection, x11rb::CURRENT_TIME)
            .expect("request");
        stand_in
            .send_event(
                false,
                root,
                EventMask::STRUCTURE_NOTIFY,
                ClientMessageEvent::new(
                    32,
                    root,
                    atom(&stand_in, "MANAGER"),
                    [x11rb::CURRENT_TIME, selection, selection_window, 0, 0],
                ),
            )
            .expect("request");
        stand_in.flush().expect("flush");
        fixture.settle();
        assert_eq!(
            fixture.window.state().capabilities.minimizes(),
            WindowCapability::Native,
            "the window manager that took the selection iconifies the window"
        );

        stand_in
            .change_property32(
                PropMode::REPLACE,
                fixture.xid,
                wm_state,
                wm_state,
                &[3, x11rb::NONE],
            )
            .expect("request");
        stand_in.unmap_window(fixture.xid).expect("request");
        stand_in.flush().expect("flush");
        fixture.settle();
        let iconic = fixture.window.state();
        assert_eq!(iconic.mode, WindowMode::Minimized, "WM_STATE stands");
        assert!(iconic.visible, "an iconic window is shown");

        fixture
            .window
            .admit_and_apply(WindowCommand::Show)
            .expect("a window shows");
        fixture.settle();
        let map_state = fixture
            .server
            .get_window_attributes(fixture.xid)
            .expect("request")
            .reply()
            .expect("the window's attributes")
            .map_state;
        assert_eq!(map_state, MapState::VIEWABLE, "Show mapped the icon");

        drop(stand_in);
        fixture.settle();
        assert_eq!(
            fixture.window.state().mode,
            WindowMode::Normal,
            "what a window manager that went wrote says nothing"
        );
        drop(started_again);
        fixture.settle();
    }

    /// A compositing manager owns the screen's `_NET_WM_CM_S0` while it runs,
    /// and under it the server reads every window unobscured, so a window
    /// stops telling a covering. One that gives the selection up, or whose
    /// client goes, announces nothing: the window tells a covering again from
    /// the next turn, not from the next time the window manager's support
    /// happens to be read. A client of the test stands in for the manager,
    /// taking the selection and announcing it with `MANAGER` as one does.
    /// Red-check: hear no change of the selection's owner, and the window
    /// keeps saying it cannot tell a covering after each way of going.
    /// ```diff linux
    /// src/window/linux/x11/window/compositing.rs
    /// -matches!(event, Event::XfixesSelectionNotify(notify) if self.heard && notify.selection == self.selection)
    /// +let _ = event;
    /// +false
    /// ```
    fn a_compositing_manager_that_goes_gives_the_covering_report_back() {
        use flui_platform::WindowCapability;
        const UNAVAILABLE: WindowCapability =
            WindowCapability::Absent(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE);

        let mut fixture = X11Fixture::open("composited");
        let root = fixture.root();
        let selection = atom(&fixture.server, "_NET_WM_CM_S0");
        fixture.settle();
        assert_eq!(
            fixture.window.state().capabilities.reports_occlusion(),
            WindowCapability::Native,
            "no compositing manager runs: the server reads a covering"
        );
        let take = |stand_in: &RustConnection| {
            let owner = stand_in.generate_id().expect("an id");
            stand_in
                .create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    owner,
                    root,
                    -1,
                    -1,
                    1,
                    1,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &CreateWindowAux::new(),
                )
                .expect("request");
            stand_in
                .set_selection_owner(owner, selection, x11rb::CURRENT_TIME)
                .expect("request");
            stand_in
                .send_event(
                    false,
                    root,
                    EventMask::STRUCTURE_NOTIFY,
                    ClientMessageEvent::new(
                        32,
                        root,
                        atom(stand_in, "MANAGER"),
                        [x11rb::CURRENT_TIME, selection, owner, 0, 0],
                    ),
                )
                .expect("request");
            stand_in.flush().expect("flush");
        };
        let connect = || {
            RustConnection::connect(None)
                .expect("the X server answers")
                .0
        };

        // (case, whether the manager's client stays connected after it goes:
        // it gives the selection up and keeps its window, or its client goes)
        let table = [
            ("it gives the selection up", true),
            ("its client goes", false),
        ];
        for (case, gives_up) in table {
            let stand_in = connect();
            take(&stand_in);
            fixture.settle();
            assert_eq!(
                fixture.window.state().capabilities.reports_occlusion(),
                UNAVAILABLE,
                "{case}: a running compositing manager takes the report away"
            );
            let kept = if gives_up {
                stand_in
                    .set_selection_owner(x11rb::NONE, selection, x11rb::CURRENT_TIME)
                    .expect("request");
                stand_in.flush().expect("flush");
                Some(stand_in)
            } else {
                drop(stand_in);
                None
            };
            fixture.settle();
            assert_eq!(
                fixture.window.state().capabilities.reports_occlusion(),
                WindowCapability::Native,
                "{case}: the report is back once the manager goes"
            );
            drop(kept);
        }
    }

    /// Hiding withdraws a window, iconic or not: a minimized window the
    /// application hides reads hidden as the command returns, while the
    /// window manager still says iconic of it, and stays hidden.
    fn a_minimized_window_that_is_hidden_reads_hidden() {
        let mut fixture = X11Fixture::open("minimized, then hidden");
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Minimized))
            .expect("a managed window minimizes");
        fixture.settle();
        let minimized = fixture.window.state();
        assert_eq!(minimized.mode, WindowMode::Minimized);
        assert!(minimized.visible, "a minimized window is shown");

        fixture
            .window
            .admit_and_apply(WindowCommand::Hide)
            .expect("a window hides");
        assert!(
            !fixture.window.state().visible,
            "hidden as the command returns"
        );
        fixture.settle();
        assert!(!fixture.window.state().visible, "and once the dust settled");

        fixture
            .window
            .admit_and_apply(WindowCommand::Show)
            .expect("a window shows");
        fixture.settle();
        assert!(fixture.window.state().visible, "shown again");
    }

    /// A window the user cannot resize takes the size its application asks
    /// for: the limits it is held at move with the request, since a window
    /// manager holds every request between them (Mutter, KWin).
    fn a_window_of_a_fixed_size_takes_the_size_it_is_asked_for() {
        let mut fixture = X11Fixture::open_with_options(
            WindowOptions::default()
                .title("fixed")
                .size(flui_platform::WindowExtent::try_new(Size::new(400.0, 300.0)).expect("one"))
                .resizable(false),
            RecordingWindowHandler::new(),
        );
        let asked = Size::new(520.0, 260.0);
        fixture
            .window
            .admit_and_apply(WindowCommand::SetSize(
                flui_platform::WindowExtent::try_new(asked).expect("an extent"),
            ))
            .expect("a window is resized");
        assert_eq!(held_between(&fixture), Some(((520, 260), (520, 260))));
        fixture.settle();
        assert_eq!(fixture.window.state().content_size, asked);
        assert_eq!(held_between(&fixture), Some(((520, 260), (520, 260))));
    }

    /// A window of a fixed size covers the screen when it is asked to and
    /// returns to its own size, not the screen's, whichever came first: a
    /// window manager keeps a window whose limits leave it one size out of a
    /// mode that has another, or in one it was fixed in (KWin, Xfwm).
    fn a_window_of_a_fixed_size_covers_the_screen_and_returns_to_it() {
        use WindowCommand::{SetMode, SetResizable};
        for mode in [WindowMode::Maximized, WindowMode::Fullscreen] {
            // Each step is what the window is asked in one turn, with the
            // window manager's answers after it.
            let ways: [(&[&[WindowCommand]], _); 4] = [
                (&[&[SetResizable(false)], &[SetMode(mode)]], true),
                (&[&[SetMode(mode)], &[SetResizable(false)]], true),
                (
                    &[
                        &[SetMode(mode)],
                        &[SetMode(WindowMode::Minimized)],
                        &[SetResizable(false)],
                        &[SetMode(mode)],
                    ],
                    true,
                ),
                (
                    &[
                        &[SetMode(mode)],
                        &[SetMode(WindowMode::Normal), SetResizable(false)],
                    ],
                    false,
                ),
            ];
            for (steps, covers) in ways {
                let case = format!("{steps:?}");
                let mut fixture = X11Fixture::open("fixed, over the screen");
                for step in steps {
                    for command in *step {
                        fixture
                            .window
                            .admit_and_apply(command.clone())
                            .expect("applied");
                    }
                    fixture.settle();
                }
                if covers {
                    assert_eq!(fixture.window.state().mode, mode, "{case}");
                    assert_eq!(held_between(&fixture), None, "{case}");
                }
                fixture
                    .window
                    .admit_and_apply(SetMode(WindowMode::Normal))
                    .expect("applied");
                fixture.settle();
                let state = fixture.window.state();
                assert_eq!(state.mode, WindowMode::Normal, "{case}");
                assert_eq!(state.content_size, Size::new(400.0, 300.0), "{case}");
                let own = (400, 300);
                assert_eq!(held_between(&fixture), Some((own, own)), "{case}");
            }
        }
    }

    /// A minimized window comes back in the mode it is asked for, also under
    /// a window manager that keeps it mapped while it is minimized (Mutter).
    fn a_minimized_window_comes_back_in_the_mode_it_is_asked_for() {
        for mode in [
            WindowMode::Normal,
            WindowMode::Maximized,
            WindowMode::Fullscreen,
        ] {
            let mut fixture = X11Fixture::open("minimized and back");
            let watcher = watch_root();
            let active_window = atom(&watcher, "_NET_ACTIVE_WINDOW");
            for asked in [WindowMode::Minimized, mode] {
                fixture
                    .window
                    .admit_and_apply(WindowCommand::SetMode(asked))
                    .expect("a managed window changes its mode");
                fixture.settle();
                assert_eq!(fixture.window.state().mode, asked, "then {mode:?}");
            }
            assert!(fixture.readback().focused, "{mode:?}: it has the keyboard");
            // Openbox unmaps the windows it minimizes, and maps them back without
            // the message Mutter needs.
            let asked = asked_of_the_manager(&watcher, active_window).count();
            assert_eq!(asked, 1, "{mode:?}: asked to come forward");
        }
    }

    /// A window hidden and shown again comes back in the mode, at the level
    /// and to the place it was hidden in, also where it is shown before the
    /// window manager let go of it: a window manager empties the state of a
    /// window it lets go of (EWMH), and places it anew as it maps it. Leaving
    /// that mode, it returns to the size it had before.
    fn a_window_hidden_and_shown_keeps_its_mode_level_and_place() {
        use WindowCommand::{Hide, SetLevel, SetMode, SetPosition, Show};
        use flui_platform::WindowLevel::AlwaysOnTop;
        for mode in [
            WindowMode::Normal,
            WindowMode::Maximized,
            WindowMode::Fullscreen,
        ] {
            for at_once in [false, true] {
                let case = format!("{mode:?}, shown at once: {at_once}");
                let mut fixture = X11Fixture::open("hidden and shown");
                let ask = |fixture: &mut X11Fixture, command, settles: bool| {
                    fixture.window.admit_and_apply(command).expect("applied");
                    if settles {
                        fixture.settle();
                    }
                };
                let display = fixture.window.state().display.expect("a display");
                let at = flui_platform::WindowPosition::try_new(
                    display,
                    flui_foundation::geometry::Point::new(137.0, 211.0),
                )
                .expect("a finite point");
                ask(&mut fixture, SetPosition(at), true);
                let normal = fixture.window.state();
                assert_eq!(normal.outer.position(), Some(at), "{case}");
                ask(&mut fixture, SetLevel(AlwaysOnTop), true);
                ask(&mut fixture, SetMode(mode), true);
                let before = fixture.window.state();
                assert_eq!((before.mode, before.level), (mode, AlwaysOnTop), "{case}");

                ask(&mut fixture, Hide, !at_once);
                let hidden = fixture.window.state();
                assert!(!hidden.visible, "{case}");
                assert_eq!((hidden.mode, hidden.level), (mode, AlwaysOnTop), "{case}");
                ask(&mut fixture, Show, true);
                let shown = fixture.window.state();
                assert!(shown.visible, "{case}");
                assert_eq!((shown.mode, shown.level), (mode, AlwaysOnTop), "{case}");
                assert_eq!(shown.outer, before.outer, "{case}");

                // A window manager still letting go of the window (KWin) keeps the
                // size it had from the one it is to return to.
                if at_once {
                    continue;
                }
                ask(&mut fixture, SetMode(WindowMode::Normal), true);
                let back = fixture.window.state();
                assert_eq!(back.mode, WindowMode::Normal, "{case}");
                assert_eq!(back.outer, normal.outer, "{case}");
            }
        }
    }

    /// What a hidden window is asked for stands when it is shown.
    fn a_hidden_window_is_shown_as_it_was_asked_to_be() {
        use flui_platform::WindowLevel;
        let mut fixture = X11Fixture::open("asked while hidden");
        let display = fixture.window.state().display.expect("a display");
        let at = flui_platform::WindowPosition::try_new(
            display,
            flui_foundation::geometry::Point::new(150.0, 180.0),
        )
        .expect("a finite point");
        for command in [
            WindowCommand::SetMode(WindowMode::Maximized),
            WindowCommand::SetLevel(WindowLevel::AlwaysOnTop),
            WindowCommand::Hide,
            WindowCommand::SetMode(WindowMode::Normal),
            WindowCommand::SetLevel(WindowLevel::AlwaysOnBottom),
            WindowCommand::SetPosition(at),
            WindowCommand::SetSize(
                flui_platform::WindowExtent::try_new(Size::new(320.0, 240.0)).expect("one"),
            ),
            WindowCommand::Show,
        ] {
            fixture.window.admit_and_apply(command).expect("applied");
            fixture.settle();
        }
        let state = fixture.window.state();
        assert_eq!(state.mode, WindowMode::Normal);
        assert_eq!(state.level, WindowLevel::AlwaysOnBottom);
        assert_eq!(state.outer.position(), Some(at));
        assert_eq!(state.content_size, Size::new(320.0, 240.0));
    }

    /// What a window is asked for in one turn stands whatever it hides and
    /// shows in between, though the window manager has answered none of it.
    fn a_window_hidden_and_shown_in_one_turn_is_as_it_was_last_asked_to_be() {
        use WindowCommand::{Hide, SetLevel, SetMode, SetSize, Show};
        use WindowMode::{Maximized, Normal};
        use flui_platform::WindowLevel::{self, AlwaysOnBottom, AlwaysOnTop};
        type Row<'a> = (&'a [WindowCommand], WindowMode, WindowLevel);
        let size =
            flui_platform::WindowExtent::try_new(Size::new(320.0, 240.0)).expect("an extent");
        let table: [Row<'_>; 7] = [
            (
                &[SetLevel(AlwaysOnTop), SetMode(Maximized), Hide, Show],
                Maximized,
                AlwaysOnTop,
            ),
            (
                &[
                    SetLevel(AlwaysOnTop),
                    SetMode(Maximized),
                    Hide,
                    Show,
                    SetMode(Normal),
                    SetLevel(WindowLevel::Normal),
                ],
                Normal,
                WindowLevel::Normal,
            ),
            (
                &[Hide, Show, SetMode(Maximized), SetLevel(AlwaysOnBottom)],
                Maximized,
                AlwaysOnBottom,
            ),
            (
                &[
                    SetLevel(AlwaysOnTop),
                    SetMode(Maximized),
                    Hide,
                    Show,
                    Hide,
                    Show,
                ],
                Maximized,
                AlwaysOnTop,
            ),
            (
                &[
                    SetLevel(AlwaysOnTop),
                    Hide,
                    SetMode(WindowMode::Minimized),
                    Show,
                    SetMode(Normal),
                    SetLevel(WindowLevel::Normal),
                ],
                Normal,
                WindowLevel::Normal,
            ),
            (
                &[SetMode(Maximized), Hide, Show, SetSize(size)],
                Normal,
                WindowLevel::Normal,
            ),
            (
                &[SetMode(Maximized), Hide, SetMode(Normal), Show],
                Normal,
                WindowLevel::Normal,
            ),
        ];
        for (commands, mode, level) in table {
            let mut fixture = X11Fixture::open("asked in one turn");
            let opened = fixture.window.state().content_size;
            for command in commands {
                fixture
                    .window
                    .admit_and_apply(command.clone())
                    .expect("applied");
            }
            fixture.settle();
            let state = fixture.window.state();
            assert!(state.visible, "{commands:?}");
            assert_eq!((state.mode, state.level), (mode, level), "{commands:?}");
            let asked = commands.iter().any(|command| matches!(command, SetSize(_)));
            if mode == Normal {
                let wanted = if asked { size } else { opened };
                assert_eq!(state.content_size, wanted, "{commands:?}");
            }
        }

        let mut fixture = X11Fixture::open("attention asked in one turn");
        let watcher = watch_root();
        let state = atom(&watcher, "_NET_WM_STATE");
        let mark = atom(&watcher, "_NET_WM_STATE_DEMANDS_ATTENTION");
        for command in [
            Hide,
            WindowCommand::RequestAttention(Some(flui_platform::Attention::UntilSeen)),
            Show,
            WindowCommand::RequestAttention(None),
        ] {
            fixture.window.admit_and_apply(command).expect("applied");
        }
        fixture.settle();
        // The window manager takes the mark off a window that has the focus,
        // so what counts is the last it was asked.
        let last = asked_of_the_manager(&watcher, state)
            .map(|message| message.data.as_data32())
            .filter(|data| data[1] == mark)
            .last();
        assert_eq!(last.map(|data| data[0]), Some(0), "the mark is taken back");
    }

    /// A window keeps its logical size when the desktop's scale changes while
    /// it is open, one the user cannot resize too; a maximized one stays
    /// maximized and returns to it.
    fn a_window_keeps_its_logical_size_as_the_scale_changes() {
        use WindowCommand::{SetMode, SetResizable};
        use x11rb::protocol::xproto::PropMode;
        use x11rb::wrapper::ConnectionExt as _;
        /// The desktop's resources as they were, though the case panics.
        struct Resources(RustConnection, u32);
        impl Resources {
            fn dpi(&self, dpi: u32) {
                let text = format!("Xft.dpi:\t{dpi}\n");
                let (name, kind) = (AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING);
                let property = (self.0).change_property8(
                    PropMode::REPLACE,
                    self.1,
                    name,
                    kind,
                    text.as_bytes(),
                );
                property.expect("request").check().expect("the resources");
            }
        }
        impl Drop for Resources {
            fn drop(&mut self) {
                let _ = self
                    .0
                    .delete_property(self.1, AtomEnum::RESOURCE_MANAGER.into());
                let _ = self.0.flush();
            }
        }
        let table: [&[WindowCommand]; 3] = [
            &[],
            &[SetResizable(false)],
            &[SetMode(WindowMode::Maximized)],
        ];
        for commands in table {
            let (server, screen) = RustConnection::connect(None).expect("the X server answers");
            let root = server.setup().roots[screen].root;
            let resources = Resources(server, root);
            resources.dpi(96);
            let states: Rc<RefCell<Vec<flui_platform::WindowState>>> = Rc::default();
            let read = Rc::clone(&states);
            let rescaled: Rc<RefCell<Vec<WindowMode>>> = Rc::default();
            let modes = Rc::clone(&rescaled);
            // The displays are watched while the loop runs, so the case is
            // steps of the frames another thread asks for.
            let app = with_log(move |_, owner| {
                let handler = RecordingWindowHandler::new();
                let size = flui_platform::WindowExtent::try_new(Size::new(320.0, 240.0));
                let options = WindowOptions::default().size(size.expect("an extent"));
                let window = owner
                    .open_window(options, Rc::clone(&handler) as _)?
                    .try_ready()?;
                let (proxy, requester) = (owner.proxy(), window.redraw_requester());
                std::thread::spawn(move || {
                    for _ in 0..100 {
                        std::thread::sleep(Duration::from_millis(50));
                        requester.request_redraw();
                    }
                    let _ = proxy.request_quit();
                });
                let proxy = owner.proxy();
                let frames = Cell::new(0);
                handler.react_to_frame(move |_| {
                    let apply = |command| window.admit_and_apply(command).expect("applied");
                    match frames.replace(frames.get() + 1) {
                        6 => {
                            read.borrow_mut().push(window.state());
                            commands.iter().cloned().for_each(apply);
                        }
                        12 => resources.dpi(144),
                        20 => {
                            modes.borrow_mut().push(window.state().mode);
                            apply(SetMode(WindowMode::Normal));
                        }
                        28 => {
                            read.borrow_mut().push(window.state());
                            let _ = proxy.request_quit();
                        }
                        _ => {}
                    }
                });
                Ok(())
            });
            let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
            platform.run(app).expect("the loop runs");
            let states = states.borrow();
            let [opened, state] = states.as_slice() else {
                panic!("the case took {} of its steps: {commands:?}", states.len());
            };
            let physical = |state: &flui_platform::WindowState| {
                let metrics = state.metrics.expect("metrics");
                let size = metrics.physical();
                (metrics.scale().get(), size.width, size.height)
            };
            assert_eq!(physical(opened), (1.0, 320, 240), "{commands:?}");
            let maximized = commands.contains(&SetMode(WindowMode::Maximized));
            let mode = if maximized {
                WindowMode::Maximized
            } else {
                WindowMode::Normal
            };
            assert_eq!(*rescaled.borrow(), [mode], "{commands:?}");
            assert_eq!(state.mode, WindowMode::Normal, "{commands:?}");
            assert_eq!(physical(state), (1.5, 480, 360), "{commands:?}");
            assert_eq!(state.content_size, opened.content_size, "{commands:?}");
        }
    }

    /// The least and the greatest content size `WM_NORMAL_HINTS` holds the
    /// window between.
    fn held_between(fixture: &X11Fixture) -> Option<((i32, i32), (i32, i32))> {
        let hints = x11rb::properties::WmSizeHints::get_normal_hints(&fixture.server, fixture.xid)
            .expect("request")
            .reply()
            .expect("the hints")?;
        hints.min_size.zip(hints.max_size)
    }

    /// A `SetMode` the window manager carries out in several answers changes
    /// the published mode once, from the mode the window left to the mode
    /// asked, and no snapshot on the way is remembered as another place than
    /// the one the window had before: a window leaving fullscreen for
    /// maximized returns to the normal rectangle it was maximized from, one
    /// leaving it for normal comes back to that rectangle. A newer request
    /// replaces the wait of an older one the window manager is still
    /// answering, also one for the mode the window is in. The window manager
    /// answers each `_NET_WM_STATE` request as a property change of its own,
    /// and openbox passes through normal mode on its way.
    fn a_fullscreen_window_changes_mode_in_one_step() {
        use WindowMode::{Fullscreen, Maximized, Normal};
        // (the mode the window enters fullscreen from, the modes asked out of
        // fullscreen with no turn between, the modes no snapshot between may
        // show)
        let table: [(_, &[_], &[_]); 4] = [
            (Maximized, &[Maximized], &[Normal]),
            (Normal, &[Maximized], &[Normal]),
            (Maximized, &[Normal], &[Maximized]),
            (Normal, &[Maximized, Fullscreen], &[Normal, Maximized]),
        ];
        for (from, asked, between) in table {
            let handler = RecordingWindowHandler::new();
            let mut fixture = X11Fixture::open_with("one step", Rc::clone(&handler));
            let displays = fixture.platform.display_snapshot().expect("the displays");
            let opened = fixture.window.state();
            let placed = |state: &flui_platform::WindowState| {
                WindowPlacement::from_state(state, &displays, false)
                    .map(|placement| (placement.display, placement.offset))
            };
            let opened_place = placed(&opened);
            let request = |fixture: &X11Fixture, mode| {
                fixture
                    .window
                    .admit_and_apply(WindowCommand::SetMode(mode))
                    .expect("openbox takes every mode");
            };
            if from == Maximized {
                request(&fixture, Maximized);
                fixture.settle();
            }
            request(&fixture, Fullscreen);
            fixture.settle();
            assert_eq!(fixture.window.state().mode, Fullscreen);
            let seen = Rc::new(RefCell::new(Vec::new()));
            let log = Rc::clone(&seen);
            let window = Rc::downgrade(&fixture.window);
            handler.react_to_state_change(move || {
                if let Some(window) = window.upgrade() {
                    log.borrow_mut().push(window.state());
                }
            });
            for &mode in asked {
                request(&fixture, mode);
            }
            fixture.settle();
            let seen = seen.borrow().clone();
            let case = format!("{from:?} then {asked:?}");
            let modes: Vec<WindowMode> = seen.iter().map(|state| state.mode).collect();
            assert!(
                !modes.iter().any(|mode| between.contains(mode)),
                "{case} read {between:?} on the way: {modes:?}"
            );
            for state in &seen {
                let returns = state
                    .normal_geometry
                    .map_or(state.outer, NormalGeometry::outer);
                assert_eq!(returns, opened.outer, "{case}: {state:?}");
                assert_eq!(placed(state), opened_place, "{case}: {state:?}");
            }
            let last = *asked.last().expect("a request");
            assert_eq!(fixture.window.state().mode, last, "{case}");
        }
    }

    /// Another client asks for out of fullscreen and maximized right after
    /// the window asked for fullscreen, so the window manager ends in a mode
    /// neither the snapshot nor the command named; the window waits for
    /// fullscreen, and returns the fixture once the window manager's state
    /// says maximized, before the loop has read it.
    fn overtake_a_fullscreen_request(fixture: &X11Fixture) {
        let server = &fixture.server;
        let net_wm_state = atom(server, "_NET_WM_STATE");
        let [horizontal, vertical, fullscreen] = [
            "_NET_WM_STATE_MAXIMIZED_HORZ",
            "_NET_WM_STATE_MAXIMIZED_VERT",
            "_NET_WM_STATE_FULLSCREEN",
        ]
        .map(|name| atom(server, name));
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Fullscreen))
            .expect("openbox takes fullscreen");
        // The window's request is on a connection of its own: were the pager's
        // two sent before it was served, the server could serve them first.
        until("the window manager to take fullscreen", || {
            state_names(server, fixture.xid).contains(&"_NET_WM_STATE_FULLSCREEN".to_owned())
        });
        // EWMH: action 1 adds, 0 removes; source 2 is a pager's request.
        for data in [[0, fullscreen, 0, 2, 0], [1, horizontal, vertical, 2, 0]] {
            server
                .send_event(
                    false,
                    fixture.root(),
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ClientMessageEvent::new(32, fixture.xid, net_wm_state, data),
                )
                .expect("request");
        }
        server.flush().expect("flush");
        until("the window manager to maximize the window", || {
            let names = state_names(server, fixture.xid);
            names.contains(&"_NET_WM_STATE_MAXIMIZED_HORZ".to_owned())
                && !names.contains(&"_NET_WM_STATE_FULLSCREEN".to_owned())
        });
    }

    /// A mode change the window manager ends elsewhere is published once the
    /// window stops waiting for it, with no event of the server's to wake the
    /// loop then: one stretch of the loop three times the wait publishes the
    /// window manager's mode well before its end, which only the loop waking
    /// for the wait's end and reading the window then explains.
    fn a_mode_change_another_client_overtakes_is_published_when_the_wait_ends() {
        let handler = RecordingWindowHandler::new();
        let fixture = X11Fixture::open_with("overtaken", Rc::clone(&handler));
        assert_eq!(fixture.window.state().mode, WindowMode::Normal);
        let maximized_at = Rc::new(Cell::new(None));
        let at = Rc::clone(&maximized_at);
        let window = Rc::downgrade(&fixture.window);
        handler.react_to_state_change(move || {
            if let Some(window) = window.upgrade()
                && window.state().mode == WindowMode::Maximized
                && at.get().is_none()
            {
                at.set(Some(Instant::now()));
            }
        });
        let asked = Instant::now();
        overtake_a_fullscreen_request(&fixture);
        run_for(&fixture.platform, Duration::from_secs(3)).expect("the loop turns");
        assert_eq!(fixture.window.state().mode, WindowMode::Maximized);
        let published = maximized_at
            .get()
            .expect("the handler heard the maximized window")
            .duration_since(asked);
        assert!(
            published < Duration::from_millis(2_000),
            "published {published:?} after the request"
        );
    }

    /// A command acts on the mode the server says, not on the mode a
    /// snapshot keeps while the window waits for a mode change: a resize
    /// asked while the snapshot still says normal of a window the window
    /// manager maximized takes the window out of maximized first, and the
    /// window ends normal at the size asked.
    fn a_command_during_a_mode_wait_acts_on_the_mode_the_server_says() {
        let mut fixture = X11Fixture::open("resized while waiting");
        overtake_a_fullscreen_request(&fixture);
        run_for(&fixture.platform, Duration::from_millis(100)).expect("the loop turns");
        assert_eq!(
            fixture.window.state().mode,
            WindowMode::Normal,
            "the snapshot still waits for fullscreen"
        );
        let size = Size::new(500.0, 400.0);
        fixture
            .window
            .admit_and_apply(WindowCommand::SetSize(
                flui_platform::WindowExtent::try_new(size).expect("an extent"),
            ))
            .expect("a window takes a size");
        fixture.settle();
        let state = fixture.window.state();
        assert_eq!(state.mode, WindowMode::Normal, "{state:?}");
        assert_eq!(state.content_size.get(), size, "{state:?}");
    }

    /// A request for the mode a settled window is in publishes nothing: the
    /// window reads that mode at once, and no snapshot of the request's wait
    /// names a rectangle the window returns to. A window another client
    /// resizes during that wait, as a user's drag of its border does, is
    /// remembered at the size it was given.
    fn a_request_for_the_mode_the_window_is_in_publishes_nothing() {
        let fixture = X11Fixture::open("asked for its own mode");
        let displays = fixture.platform.display_snapshot().expect("the displays");
        let request_normal = || {
            fixture
                .window
                .admit_and_apply(WindowCommand::SetMode(WindowMode::Normal))
                .expect("openbox takes every mode");
        };
        let settled = fixture.window.state();
        assert_eq!(settled.mode, WindowMode::Normal);
        request_normal();
        // Longer than the window waits for any mode.
        run_for(&fixture.platform, Duration::from_millis(1_500)).expect("the loop turns");
        let after = fixture.window.state();
        assert_eq!(
            after.revision, settled.revision,
            "a request for the mode the window is in published a revision"
        );

        request_normal();
        let resized = Size::new(460.0, 330.0);
        fixture
            .server
            .configure_window(
                fixture.xid,
                &ConfigureWindowAux::new().width(460).height(330),
            )
            .expect("request");
        fixture.server.flush().expect("flush");
        turn_until(&fixture, "the resize", || {
            fixture.window.state().content_size.get() == resized
        });
        let state = fixture.window.state();
        assert_eq!(state.normal_geometry, None, "{state:?}");
        let placement =
            WindowPlacement::from_state(&state, &displays, false).expect("a placed window");
        assert_eq!(placement.size.get(), resized, "{state:?}");
    }

    /// A command acts on the window as it is, not as its last snapshot had
    /// it. Another client has the window manager iconify the window and then
    /// asks the window to close, before the loop turns: the handler hears the
    /// close request in the turn that hears the window went iconic, before
    /// the window read itself again, and the command it answers with, which
    /// it was admitted before, still takes the window out of its icon.
    fn a_command_acts_on_the_window_as_it_is_now() {
        let handler = RecordingWindowHandler::new();
        // The pointer is nowhere near: a window it left as it went iconic
        // would read itself for the hover it lost.
        crate::x11_input::park_pointer();
        let mut fixture = X11Fixture::open_with("restored", Rc::clone(&handler));
        let capabilities = fixture.window.state().capabilities;
        let window = Rc::downgrade(&fixture.window);
        handler.react_to_close_request(move || {
            if let Some(window) = window.upgrade() {
                let restore = WindowCommand::SetMode(WindowMode::Normal)
                    .admit(&capabilities)
                    .expect("a managed window takes its mode");
                window.apply(restore).expect("the window leaves its icon");
            }
            CloseDecision::KeepOpen
        });

        let server = &fixture.server;
        let change_state = atom(server, "WM_CHANGE_STATE");
        let wm_state = atom(server, "WM_STATE");
        // ICCCM 4.1.4: a client message to the root window asks the window
        // manager for the iconic state (3).
        server
            .send_event(
                false,
                fixture.root(),
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ClientMessageEvent::new(32, fixture.xid, change_state, [3, 0, 0, 0, 0]),
            )
            .expect("request");
        server.flush().expect("flush");
        until("the window manager to iconify the window", || {
            server
                .get_property(false, fixture.xid, wm_state, wm_state, 0, 1)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| reply.value32()?.next())
                == Some(3)
        });
        send_close(server, fixture.xid);
        // A round trip: the server has sent the window the request before
        // the loop turns.
        server
            .get_input_focus()
            .expect("request")
            .reply()
            .expect("the focus");

        fixture.settle();
        assert_eq!(handler.count(&HandlerCall::CloseRequested), 1);
        assert_eq!(
            fixture.window.state().mode,
            WindowMode::Normal,
            "the command took the window out of its icon"
        );
        let map_state = fixture
            .server
            .get_window_attributes(fixture.xid)
            .expect("request")
            .reply()
            .expect("the window's attributes")
            .map_state;
        assert_eq!(map_state, MapState::VIEWABLE, "and the server maps it");
    }

    /// A command tells the window's handler what it read of the window only
    /// once its own state is committed. In the turn that changed a minimized
    /// window's frame, another window's handler shows it, so the show reads
    /// the window anew; the window's own handler minimizes it again as it
    /// hears the state change. The window manager hears the show's map, then
    /// the handler's minimize, and the window ends minimized: a handler told
    /// in the middle of the show would have its minimize undone by the map
    /// that follows it.
    fn a_window_minimized_as_it_hears_its_show_stays_minimized() {
        let asker = RecordingWindowHandler::new();
        let mut fixture = X11Fixture::open_with("asker", Rc::clone(&asker));
        let handler = RecordingWindowHandler::new();
        let shown = fixture
            .platform
            .open_window(
                WindowOptions::default().title("shown").size(
                    flui_platform::WindowExtent::try_new(Size::new(300.0, 200.0))
                        .expect("an extent"),
                ),
                Rc::clone(&handler) as Rc<dyn WindowHandler>,
            )
            .expect("an X11 window opens");
        let xid = xid_of(shown.as_ref());
        shown
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Minimized))
            .expect("a managed window minimizes");
        fixture.settle();
        let minimized = shown.state();
        assert_eq!(minimized.mode, WindowMode::Minimized);

        // Admitted against what was read before the turn: a read in the
        // handler would tell the window's handler first.
        let capabilities = minimized.capabilities;
        let window = Rc::downgrade(&shown);
        asker.react_to_close_request(move || {
            if let Some(window) = window.upgrade() {
                let show = WindowCommand::Show
                    .admit(&capabilities)
                    .expect("a window shows");
                window.apply(show).expect("the window shows");
            }
            CloseDecision::KeepOpen
        });
        let armed = Rc::new(std::cell::Cell::new(true));
        let window = Rc::downgrade(&shown);
        handler.react_to_state_change({
            let armed = Rc::clone(&armed);
            move || {
                if armed.replace(false)
                    && let Some(window) = window.upgrade()
                {
                    let minimize = WindowCommand::SetMode(WindowMode::Minimized)
                        .admit(&window.state().capabilities)
                        .expect("a managed window minimizes");
                    window.apply(minimize).expect("the window minimizes");
                }
            }
        });

        let server = &fixture.server;
        // Any client may write the frame the window manager put around the
        // window: the window reads a new outer size.
        server
            .change_property32(
                PropMode::REPLACE,
                xid,
                atom(server, "_NET_FRAME_EXTENTS"),
                AtomEnum::CARDINAL,
                &[7, 7, 7, 7],
            )
            .expect("request");
        send_close(server, fixture.xid);
        // A round trip: one turn hears the frame's change and the request.
        server
            .get_input_focus()
            .expect("request")
            .reply()
            .expect("the focus");

        fixture.settle();
        assert_eq!(asker.count(&HandlerCall::CloseRequested), 1);
        assert!(!armed.get(), "the handler heard the state change");
        assert_eq!(
            shown.state().mode,
            WindowMode::Minimized,
            "the handler's minimize stands"
        );
        shown.close_for_cleanup();
        fixture.settle();
    }

    /// A stream of events that never runs dry leaves the frames their turns:
    /// here each change of the window's state makes the next (as a resize
    /// that answers a resize does), so there is always another event to
    /// read, and the frames the window asks for are delivered between them,
    /// not once the stream ends.
    fn a_stream_of_events_leaves_the_frames_their_turns() {
        /// How many state changes follow one another.
        const STREAM: u32 = 200;

        let handler = RecordingWindowHandler::new();
        let mut fixture = X11Fixture::open_with("feedback", Rc::clone(&handler));
        let other = Rc::new(
            RustConnection::connect(None)
                .expect("the X server answers")
                .0,
        );
        let extents = atom(&other, "_NET_FRAME_EXTENTS");
        let xid = fixture.xid;
        // The frame the window manager is said to have put around the
        // window: each value is another outer rectangle, another snapshot.
        let reframe = {
            let other = Rc::clone(&other);
            move |width: u32| {
                other
                    .change_property32(
                        PropMode::REPLACE,
                        xid,
                        extents,
                        AtomEnum::CARDINAL,
                        &[width; 4],
                    )
                    .expect("request");
                // Two round trips: the server has sent the window its
                // property's change before the loop looks for an event.
                for _ in 0..2 {
                    other
                        .get_input_focus()
                        .expect("request")
                        .reply()
                        .expect("the focus");
                }
            }
        };
        let left = Rc::new(std::cell::Cell::new(STREAM));
        let frames_meanwhile = Rc::new(std::cell::Cell::new(0_u32));
        handler.react_to_state_change({
            let (left, reframe) = (Rc::clone(&left), reframe.clone());
            move || {
                if left.get() > 0 {
                    left.set(left.get() - 1);
                    reframe(40 + left.get() % 2);
                }
            }
        });
        let redraw = fixture.window.redraw_requester();
        handler.react_to_frame({
            let (left, frames) = (Rc::clone(&left), Rc::clone(&frames_meanwhile));
            let redraw = Arc::clone(&redraw);
            move |_| {
                if left.get() > 0 {
                    frames.set(frames.get() + 1);
                    redraw.request_redraw();
                }
            }
        });

        redraw.request_redraw();
        reframe(39);
        let deadline = Instant::now() + Duration::from_secs(30);
        while left.get() > 0 {
            assert!(Instant::now() < deadline, "the stream never ran dry");
            run_for(&fixture.platform, Duration::from_millis(20)).expect("the loop turns");
        }
        assert!(
            frames_meanwhile.get() >= STREAM / 2,
            "{} frames were delivered while {STREAM} events streamed",
            frames_meanwhile.get()
        );
        fixture.settle();
    }

    /// The names of the atoms `xid` lists in `property`, in their order.
    fn atom_names(server: &RustConnection, xid: u32, property: &str) -> Vec<String> {
        let atoms: Vec<u32> = server
            .get_property(false, xid, atom(server, property), AtomEnum::ATOM, 0, 64)
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .map_or_default(Iterator::collect);
        atoms
            .into_iter()
            .map(|atom| {
                let name = server
                    .get_atom_name(atom)
                    .expect("request")
                    .reply()
                    .expect("the name")
                    .name;
                String::from_utf8(name).expect("an atom name")
            })
            .collect()
    }

    /// The counters `xid` names in `_NET_WM_SYNC_REQUEST_COUNTER`: the one a
    /// window manager without frame synchronisation waits on, then the
    /// extended one.
    pub(crate) fn resize_counters(server: &RustConnection, xid: u32) -> [u32; 2] {
        let counters: Vec<u32> = server
            .get_property(
                false,
                xid,
                atom(server, "_NET_WM_SYNC_REQUEST_COUNTER"),
                AtomEnum::CARDINAL,
                0,
                2,
            )
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .map_or_default(Iterator::collect);
        counters
            .try_into()
            .expect("a window on a server with SYNC names two counters")
    }

    /// A connection that reads counters as a window manager does, with the
    /// SYNC extension initialised on it.
    pub(crate) fn counter_reader() -> RustConnection {
        let reader = RustConnection::connect(None)
            .expect("the X server answers")
            .0;
        reader
            .sync_initialize(3, 1)
            .expect("request")
            .reply()
            .expect("Xvfb has SYNC");
        reader
    }

    /// The value of `counter` on the server now.
    pub(crate) fn counter_value(reader: &RustConnection, counter: u32) -> i64 {
        let value = reader
            .sync_query_counter(counter)
            .expect("request")
            .reply()
            .expect("the counter")
            .counter_value;
        (i64::from(value.hi) << 32) | i64::from(value.lo)
    }

    /// Send `xid` the window manager's `_NET_WM_SYNC_REQUEST` for `value`,
    /// waited for on the extended counter when `extended`.
    pub(crate) fn send_sync_request(server: &RustConnection, xid: u32, value: i64, extended: bool) {
        let bits = value.cast_unsigned();
        let low = u32::try_from(bits & 0xFFFF_FFFF).expect("a low half");
        let high = u32::try_from(bits >> 32).expect("a high half");
        let message = ClientMessageEvent::new(
            32,
            xid,
            atom(server, "WM_PROTOCOLS"),
            [
                atom(server, "_NET_WM_SYNC_REQUEST"),
                x11rb::CURRENT_TIME,
                low,
                high,
                u32::from(extended),
            ],
        );
        server
            .send_event(false, xid, EventMask::NO_EVENT, message)
            .expect("request");
        server.flush().expect("flush");
    }

    /// Turn the fixture's loop until `done` holds, bounded at 5 s.
    pub(crate) fn turn_until(fixture: &X11Fixture, what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            run_for(&fixture.platform, Duration::from_millis(20)).expect("the loop turns");
        }
    }

    /// An alert is the server's bell, which any client of the desktop hears
    /// (XKB's bell event), and one kept past the loop rings nothing.
    fn the_desktops_bell_is_the_servers() {
        use x11rb::protocol::Event;
        use x11rb::protocol::xkb::{ConnectionExt as _, EventType, ID, MapPart, SelectEventsAux};

        let (listener, _) = RustConnection::connect(None).expect("the X server answers");
        let hears = listener
            .xkb_use_extension(1, 0)
            .expect("request")
            .reply()
            .expect("the server's XKB");
        assert!(hears.supported, "the server has XKB");
        listener
            .xkb_select_events(
                u16::from(ID::USE_CORE_KBD),
                EventType::from(0_u16),
                EventType::BELL_NOTIFY,
                MapPart::from(0_u16),
                MapPart::from(0_u16),
                &SelectEventsAux::new(),
            )
            .expect("request")
            .check()
            .expect("the listener is told of bells");
        // The volumes of the bells the server has told of since the last call.
        let bells = || {
            listener.sync().expect("the server answers");
            std::iter::from_fn(|| listener.poll_for_event().expect("the server's events"))
                .filter_map(|event| match event {
                    Event::XkbBellNotify(bell) => Some(bell.percent),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let volume = listener
            .get_keyboard_control()
            .expect("request")
            .reply()
            .expect("the bell the user set")
            .bell_percent;
        let platform = CurrentHost::X11.start().expect("the X11 platform");
        let kept: Rc<RefCell<Option<Bell>>> = Rc::default();
        let log = AppLog::new();
        let keep = Rc::clone(&kept);
        log.bootstrap(move |owner| {
            quit_after(owner.proxy(), Duration::from_millis(100));
            let bell = owner.bell().expect("an X server has a bell");
            bell.ring();
            bell.ring();
            keep.replace(Some(bell));
            Ok(())
        });
        platform
            .run(Rc::clone(&log) as Rc<dyn AppHandler>)
            .expect("the loop runs");
        assert_eq!(bells(), [volume; 2]);

        kept.take().expect("the loop started").ring();
        assert_eq!(bells(), [0; 0], "a bell rang after its loop ended");
    }

    /// The server's screen saver, set to a second, stays off while a window
    /// keeps its screen on, comes on once the window lets it go, and does so
    /// too when it closes without a word.
    ///
    /// Red-check: keep the saver suspended past the close; suspend nothing.
    /// ```diff linux
    /// src/window/linux/x11/window.rs
    /// -self.screen_on.let_go();
    /// ```
    /// ```diff linux
    /// src/window/linux/x11/window/screen.rs
    /// -saver.suspend(true);
    /// ```
    fn a_window_keeps_the_servers_screen_saver_off() {
        use x11rb::protocol::screensaver::{ConnectionExt as _, State};
        use x11rb::protocol::xproto::{Blanking, Exposures, ScreenSaver};

        /// What the server came with, given back as the case ends or fails.
        struct Saver<'a>(&'a RustConnection, i16);
        impl Saver<'_> {
            fn after(&self, seconds: i16) {
                self.0
                    .set_screen_saver(seconds, 0, Blanking::DEFAULT, Exposures::DEFAULT)
                    .expect("request")
                    .check()
                    .expect("the server sets its saver");
            }
        }
        impl Drop for Saver<'_> {
            fn drop(&mut self) {
                self.after(self.1);
            }
        }

        let (server, screen) = RustConnection::connect(None).expect("the X server answers");
        let root = server.setup().roots[screen].root;
        let came_with = server
            .get_screen_saver()
            .expect("request")
            .reply()
            .expect("the saver's settings");
        let saver = Saver(&server, i16::try_from(came_with.timeout).unwrap_or(0));
        let is_on = || {
            let info = server
                .screensaver_query_info(root)
                .expect("request")
                .reply()
                .expect("the saver's state");
            info.state == u8::from(State::ON)
        };
        let user_comes_back = || {
            server
                .force_screen_saver(ScreenSaver::RESET)
                .expect("request")
                .check()
                .expect("the saver is reset");
        };
        let keep = |fixture: &X11Fixture, on| {
            fixture
                .window
                .admit_and_apply(WindowCommand::KeepScreenOn(on))
                .expect("an X11 window keeps its screen on");
        };

        let film = X11Fixture::open("a film");
        saver.after(1);
        turn_until(&film, "the saver of a window that asks for nothing", is_on);

        for closes in [false, true] {
            keep(&film, true);
            user_comes_back();
            let deadline = Instant::now() + Duration::from_millis(2500);
            while Instant::now() < deadline {
                run_for(&film.platform, Duration::from_millis(20)).expect("the loop turns");
                assert!(!is_on(), "the window keeps the screen on");
            }
            if closes {
                film.window
                    .admit_and_apply(WindowCommand::Close)
                    .expect("the window closes");
            } else {
                keep(&film, false);
            }
            turn_until(&film, "the saver once the window let go", is_on);
        }
        user_comes_back();
    }

    /// The desktop, which dims and locks by a timer of its own beside the
    /// server's saver, hears of a window that keeps its screen on, and of the
    /// end of it, also by the window's close.
    ///
    /// Red-check: suspend the server's saver alone.
    /// ```diff linux
    /// src/window/linux/desktop_idle.rs
    /// -if let Err(error) = keep(connect(), &application, dropped).await {
    /// +let _ = (&application, dropped);
    /// +if let Err(error) = Ok::<(), zbus::Error>(()) {
    /// ```
    fn a_window_keeps_the_desktops_session_from_idling() {
        let Some(session) = SessionSaver::serve() else {
            eprintln!("skipped: no dbus-daemon for a session bus of the harness's own");
            return;
        };
        let program = std::env::current_exe().expect("the test's executable");
        let program = program
            .file_stem()
            .expect("a file's name")
            .to_string_lossy();
        let film = X11Fixture::open("a film");
        let mut expected: Vec<String> = Vec::new();
        for (command, said) in [
            (
                WindowCommand::KeepScreenOn(true),
                format!("inhibit {program}"),
            ),
            (WindowCommand::KeepScreenOn(false), "uninhibit 1".to_owned()),
            (
                WindowCommand::KeepScreenOn(true),
                format!("inhibit {program}"),
            ),
            (WindowCommand::Close, "uninhibit 3".to_owned()),
        ] {
            film.window
                .admit_and_apply(command)
                .expect("an X11 window keeps its screen on");
            expected.push(said);
            turn_until(&film, "the desktop's session to hear of it", || {
                session.heard() == expected
            });
        }
    }

    /// A window lists the window manager's ping among its protocols and
    /// answers it as its loop turns on the owner thread: the message goes back
    /// to the root with nothing changed but its window, where a window manager
    /// hears it, and nothing answers while the owner does not turn, so a
    /// window manager sees an owner that hangs. The answer is on the wire
    /// before the turn runs any application code: a frame's handler in the
    /// same turn finds it already arrived.
    fn a_window_answers_the_window_managers_ping() {
        let handler = RecordingWindowHandler::new();
        let fixture = X11Fixture::open_with("ping", Rc::clone(&handler));
        let root = fixture.root();
        assert_eq!(
            atom_names(&fixture.server, fixture.xid, "WM_PROTOCOLS"),
            ["WM_DELETE_WINDOW", "_NET_WM_PING", "_NET_WM_SYNC_REQUEST"],
            "the protocols a window takes"
        );
        // A stand-in window manager, hearing the root's substructure.
        let manager = Rc::new(
            RustConnection::connect(None)
                .expect("the X server answers")
                .0,
        );
        manager
            .change_window_attributes(
                root,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .expect("request")
            .check()
            .expect("the root's substructure is heard");
        let protocols = atom(&manager, "WM_PROTOCOLS");
        let ping_atom = atom(&manager, "_NET_WM_PING");
        let ping = |time: u32| [ping_atom, time, fixture.xid, 0, 0];
        let send_ping = |time: u32| {
            manager
                .send_event(
                    false,
                    fixture.xid,
                    EventMask::NO_EVENT,
                    ClientMessageEvent::new(32, fixture.xid, protocols, ping(time)),
                )
                .expect("request");
            // A round trip: the server has queued the ping for the window.
            manager
                .get_input_focus()
                .expect("request")
                .reply()
                .expect("the focus");
        };
        let answers = {
            let manager = Rc::clone(&manager);
            move || {
                // A round trip: what the server sent before it has arrived.
                manager
                    .get_input_focus()
                    .expect("request")
                    .reply()
                    .expect("the focus");
                let mut answers = Vec::new();
                while let Some(event) = manager.poll_for_event().expect("the connection") {
                    if let Event::ClientMessage(message) = event
                        && message.window == root
                        && message.type_ == protocols
                        && message.format == 32
                    {
                        answers.push(message.data.as_data32());
                    }
                }
                answers
            }
        };

        send_ping(0x0BAD_CAFE);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            answers(),
            Vec::<[u32; 5]>::new(),
            "nothing answers while the owner does not turn"
        );
        let mut heard = Vec::new();
        turn_until(&fixture, "the ping's answer", || {
            heard.extend(answers());
            !heard.is_empty()
        });
        assert_eq!(heard, [ping(0x0BAD_CAFE)], "the ping goes back as it came");

        // A ping, then the window manager's close, heard in one turn: the
        // handler the close asks, which holds the owner thread, waits a
        // bounded time for the answer to the ping heard just before.
        let asked = Rc::new(RefCell::new(None));
        handler.react_to_close_request({
            let asked = Rc::clone(&asked);
            move || {
                let deadline = Instant::now() + Duration::from_millis(500);
                let mut heard = answers();
                while heard.is_empty() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                    heard = answers();
                }
                *asked.borrow_mut() = Some(heard);
                CloseDecision::KeepOpen
            }
        });
        send_ping(0x0000_F00D);
        send_close(&manager, fixture.xid);
        turn_until(&fixture, "the close request", || asked.borrow().is_some());
        assert_eq!(
            asked.borrow().clone(),
            Some(vec![ping(0x0000_F00D)]),
            "the answer was sent before the turn's next handler ran"
        );
    }

    /// A window manager that waits for a window's counter before it draws a
    /// resize sees the counter take the request's value once the window has
    /// drawn the frame the resize asked for, at the new size, and not before:
    /// that frame still reads the counter as it was. A configure that kept
    /// the size asks for no frame and is answered at the loop's turn.
    fn a_synchronised_resize_is_answered_after_its_frame() {
        let handler = RecordingWindowHandler::new();
        let fixture = X11Fixture::open_with("synchronised", Rc::clone(&handler));
        let [basic, extended] = resize_counters(&fixture.server, fixture.xid);
        let reader = Rc::new(counter_reader());
        // What each frame finds: the counter, and the window's width.
        let frames = Rc::new(RefCell::new(Vec::new()));
        handler.react_to_frame({
            let (reader, frames) = (Rc::clone(&reader), Rc::clone(&frames));
            let window = Rc::downgrade(&fixture.window);
            move |_| {
                let width = window
                    .upgrade()
                    .map(|window| window.state().content_size.get().width);
                frames
                    .borrow_mut()
                    .push((counter_value(&reader, basic), width));
            }
        });

        // A value with a high word: the window manager asks, then resizes
        // the window, which openbox carries out.
        let resized = (1_i64 << 32) + 7;
        send_sync_request(&fixture.server, fixture.xid, resized, false);
        fixture
            .server
            .configure_window(
                fixture.xid,
                &ConfigureWindowAux::new().width(460).height(330),
            )
            .expect("request");
        fixture.server.flush().expect("flush");
        turn_until(&fixture, "the resize's answer", || {
            counter_value(&reader, basic) == resized
        });
        // The first frame at the new size is the one the answer waits for;
        // a later one (the resize's `Expose`) may already read it.
        let seen = frames.borrow().clone();
        let first_resized = seen
            .iter()
            .find(|(_, width)| *width == Some(460.0))
            .unwrap_or_else(|| panic!("a frame at the new size: {seen:?}"));
        assert_ne!(
            first_resized.0, resized,
            "the counter waits for the frame: {seen:?}"
        );
        assert_eq!(
            counter_value(&reader, extended),
            0,
            "openbox synchronises no frames: the basic counter alone"
        );

        // A configure that kept the size, as a window manager sends for a
        // move (ICCCM §4.1.5), asks for no frame.
        let moved = resized + 1;
        let frames_before = frames.borrow().len();
        send_sync_request(&fixture.server, fixture.xid, moved, false);
        let configure = ConfigureNotifyEvent {
            response_type: x11rb::protocol::xproto::CONFIGURE_NOTIFY_EVENT,
            sequence: 0,
            event: fixture.xid,
            window: fixture.xid,
            above_sibling: x11rb::NONE,
            x: 120,
            y: 90,
            width: 460,
            height: 330,
            border_width: 0,
            override_redirect: false,
        };
        fixture
            .server
            .send_event(false, fixture.xid, EventMask::STRUCTURE_NOTIFY, configure)
            .expect("request");
        fixture.server.flush().expect("flush");
        turn_until(&fixture, "the move's answer", || {
            counter_value(&reader, basic) == moved
        });
        assert_eq!(
            frames.borrow().len(),
            frames_before,
            "answered with no frame"
        );
    }

    /// A window manager that waits on the extended counter may take any change of the
    /// counter for its answer (xfwm4 does): the counter reads as it was while the frame at
    /// the new size draws, and changes once, to an even value no lower than the request's.
    /// The basic counter tells nothing of it. A frame whose handler panics leaves no request
    /// waiting.
    fn the_extended_counter_tells_the_answer_alone() {
        let handler = RecordingWindowHandler::new();
        let fixture = X11Fixture::open_with("extended", Rc::clone(&handler));
        let [basic, extended] = resize_counters(&fixture.server, fixture.xid);
        let reader = Rc::new(counter_reader());
        // What each frame at the new size finds.
        let during = Rc::new(RefCell::new(Vec::new()));
        handler.react_to_frame({
            let (reader, during) = (Rc::clone(&reader), Rc::clone(&during));
            let window = Rc::downgrade(&fixture.window);
            move |_| {
                let width = window
                    .upgrade()
                    .map(|window| window.state().content_size.get().width);
                if width == Some(470.0) {
                    during.borrow_mut().push(counter_value(&reader, extended));
                }
                assert_ne!(width, Some(480.0), "a frame's handler panics");
            }
        });
        let resize = |value: i64, width: u32| {
            send_sync_request(&fixture.server, fixture.xid, value, true);
            fixture
                .server
                .configure_window(fixture.xid, &ConfigureWindowAux::new().width(width))
                .expect("request");
            fixture.server.flush().expect("flush");
        };
        resize(41, 470);
        turn_until(&fixture, "the extended answer", || {
            counter_value(&reader, extended) == 42
        });
        {
            let during = during.borrow();
            assert_eq!(during.first(), Some(&0), "told nothing yet: {during:?}");
            assert!(
                during.iter().all(|value| [0, 42].contains(value)),
                "told once: {during:?}"
            );
        }

        resize(50, 480);
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            turn_until(&fixture, "the panicking frame", || false);
        }))
        .expect_err("the handler's panic goes on");
        let text = flui_foundation::panic::payload_text(unwound.as_ref()).unwrap_or_default();
        assert!(
            text.contains("a frame's handler panics"),
            "not a timeout: {text}"
        );
        // Another connection reads the counter, so the server may answer it
        // before it takes the window's last request.
        let deadline = Instant::now() + Duration::from_secs(5);
        while counter_value(&reader, extended) != 50 {
            assert!(Instant::now() < deadline, "the resize is answered");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            counter_value(&reader, basic),
            0,
            "asked on the other counter"
        );
        // A later frame of that width would panic as the fixture closes.
        handler.react_to_frame(|_| {});
    }

    /// Two windows of one platform whose frame handlers both panic in one
    /// turn: each still gets its frame, and the panic that goes on is the one
    /// raised first.
    fn a_frame_handlers_panic_leaves_the_other_windows_their_frames() {
        let platform = X11Platform::try_new().expect("the X11 platform");
        let ran = Rc::new(RefCell::new(Vec::new()));
        let windows: Vec<_> = ["first", "second"]
            .into_iter()
            .map(|name| {
                let handler = RecordingWindowHandler::new();
                let window = platform
                    .open_window(
                        WindowOptions::default().title(name),
                        Rc::clone(&handler) as _,
                    )
                    .expect("an X11 window opens");
                (name, handler, window)
            })
            .collect();
        run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        for (name, handler, _) in &windows {
            let ran = Rc::clone(&ran);
            let name = *name;
            handler.react_to_frame(move |_| {
                ran.borrow_mut().push(name);
                panic!("{name} panics");
            });
        }
        for (_, _, window) in &windows {
            window.request_redraw();
        }
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_for(&platform, Duration::from_millis(200)).expect("the loop turns");
        }))
        .expect_err("a handler's panic goes on");
        let ran = ran.borrow().clone();
        assert_eq!(ran.len(), 2, "each window got its frame: {ran:?}");
        assert_eq!(
            flui_foundation::panic::payload_text(unwound.as_ref()),
            Some(format!("{} panics", ran[0]).as_str()),
            "the first panic goes on"
        );
        for (_, _, window) in windows {
            window.close_for_cleanup();
        }
        run_for(&platform, Duration::from_millis(100)).expect("the loop turns");
    }
}
