//! The native Wayland host against a compositor the test scripts
//! (`flui_native::testing::wayland_compositor`): the wire protocol over a
//! socket of the case's own, to the unmodified host, for what no installed
//! compositor does on demand: bounds on a window's size, a scale change while
//! the host runs, a seat too old to tell its repeat, a strict buffer-scale
//! rule on cursors, frame callbacks it never answers, an output removed under
//! a window, a configure storm, and a connection closed in the middle of a
//! request.
//!
//! Its own harness: the cursor theme the host draws from is the harness's own
//! (one written into a private directory and named in the process's
//! environment before any thread starts), so a case knows the size of every
//! image the theme gives. The session bus it names is private too (none
//! without a `dbus-daemon`). Nothing else is needed: the compositor is a thread
//! of the case, and libwayland-client and libxkbcommon are loaded as the host
//! loads them.

fn main() {
    #[cfg(target_os = "linux")]
    cases::main();
}

// The session bus the host's services are asked over.
#[cfg(target_os = "linux")]
#[path = "common/desktop_session.rs"]
mod desktop_session;
#[cfg(target_os = "linux")]
#[path = "../src/hold.rs"]
mod hold;
#[cfg(target_os = "linux")]
#[path = "wayland_scripted/popups.rs"]
mod popups;
#[cfg(target_os = "linux")]
#[path = "common/private_bus.rs"]
mod private_bus;

#[cfg(target_os = "linux")]
mod cases {
    use crate::hold::hold_for;
    use flui_foundation::testing::capability::Capability;
    use flui_foundation::testing::eventually;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc::{RecvTimeoutError, Sender};
    use std::time::{Duration, Instant};

    use flui_foundation::geometry::Size;
    use flui_foundation::{
        FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration,
        UiRuntimeId, event_epoch,
    };
    use flui_native::testing::portal::PortalParentRequest;
    use flui_native::testing::wayland::{
        MAX_BUFFER_SCALE, compositor_report, cursor_report, present, run_for,
    };
    use flui_native::testing::wayland_compositor::{
        ClientActivity, Configure, HangUp, KEY_A, Offer, OutputOffer, Refreshes,
        ScriptedCompositor, Step, ToplevelState,
    };
    use flui_native::{HostWindow, Platform as _, WaylandPlatform};
    use flui_platform::PortalParent;
    use flui_platform::capability::{Bell, ForwardToken, WayBack};
    use flui_platform::input::keyboard::{KeyPress, KeyState, Modifiers};
    use flui_platform::input::pointer::{PointerEvent, TouchpadSwipePhase};
    use flui_platform::{
        Attention, Availability, FrameRequest, IconImage, PlatformInput, SettledFrames,
        SizeConstraints, SurfaceChange, SwapChainStatistics, WindowCapability, WindowCommand,
        WindowIcon, WindowOptions, WindowPosition,
    };
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};

    use crate::desktop_session::SessionSaver;
    use crate::popups;
    use crate::private_bus::PrivateBus;

    /// The cursor theme the harness writes and names.
    const THEME: &str = "flui-scripted";

    /// How long a case waits for what it expects before it fails.
    const PATIENCE: Duration = Duration::from_secs(10);

    pub(super) fn main() {
        let theme = tempfile::tempdir().expect("a directory for the cursor theme");
        write_theme(theme.path());
        let bus = PrivateBus::start();
        name_session(theme.path(), bus.as_ref());
        let arguments = libtest_mimic::Arguments::from_args();
        let trials = [
            (
                "a_window_opens_within_the_compositors_bounds",
                a_window_opens_within_the_compositors_bounds as fn(),
            ),
            (
                "a_modifier_reaches_the_pointer_of_a_window_without_the_keyboard",
                a_modifier_reaches_the_pointer_of_a_window_without_the_keyboard,
            ),
            (
                "a_theme_cursor_is_drawn_again_when_its_window_changes_scale",
                a_theme_cursor_is_drawn_again_when_its_window_changes_scale,
            ),
            (
                "a_theme_cursor_its_scale_does_not_divide_goes_through_a_viewport",
                a_theme_cursor_its_scale_does_not_divide_goes_through_a_viewport,
            ),
            (
                "a_seat_too_old_to_tell_its_repeat_repeats_a_held_key",
                a_seat_too_old_to_tell_its_repeat_repeats_a_held_key,
            ),
            (
                "a_window_the_compositor_never_draws_keeps_the_loop_turning",
                a_window_the_compositor_never_draws_keeps_the_loop_turning,
            ),
            (
                "a_moving_wake_deadline_polls_no_window_the_compositor_never_draws",
                a_moving_wake_deadline_polls_no_window_the_compositor_never_draws,
            ),
            (
                "a_frame_starts_as_late_as_the_compositor_takes_it",
                a_frame_starts_as_late_as_the_compositor_takes_it,
            ),
            (
                "a_window_the_compositor_never_configures_holds_nothing",
                a_window_the_compositor_never_configures_holds_nothing,
            ),
            (
                "a_fractional_scale_no_screen_has_leaves_the_window_at_its_scale",
                a_fractional_scale_no_screen_has_leaves_the_window_at_its_scale,
            ),
            (
                "an_owned_window_names_its_owner_to_the_compositor",
                an_owned_window_names_its_owner_to_the_compositor,
            ),
            (
                "an_output_removed_under_a_window_leaves_it_on_the_others",
                an_output_removed_under_a_window_leaves_it_on_the_others,
            ),
            (
                "two_outputs_of_different_scales_are_each_their_own_logical_pixels",
                two_outputs_of_different_scales_are_each_their_own_logical_pixels,
            ),
            (
                "a_configure_storm_settles_on_the_last_configure",
                a_configure_storm_settles_on_the_last_configure,
            ),
            (
                "a_configure_takes_effect_with_the_frame_drawn_at_its_size",
                a_configure_takes_effect_with_the_frame_drawn_at_its_size,
            ),
            (
                "a_configure_no_frame_takes_up_is_committed_without_one",
                a_configure_no_frame_takes_up_is_committed_without_one,
            ),
            (
                "a_configure_waits_for_the_frame_on_its_way",
                a_configure_waits_for_the_frame_on_its_way,
            ),
            (
                "a_frame_that_presents_nothing_holds_no_configure_back",
                a_frame_that_presents_nothing_holds_no_configure_back,
            ),
            (
                "a_mode_the_compositor_reaches_in_two_configures_is_published_once",
                a_mode_the_compositor_reaches_in_two_configures_is_published_once,
            ),
            (
                "a_mode_the_compositor_does_not_carry_out_is_published_when_the_wait_ends",
                a_mode_the_compositor_does_not_carry_out_is_published_when_the_wait_ends,
            ),
            (
                "a_compositor_that_hangs_up_while_a_window_opens_fails_the_open",
                a_compositor_that_hangs_up_while_a_window_opens_fails_the_open,
            ),
            (
                "a_compositor_that_hangs_up_on_a_frame_ends_the_loop_with_an_error",
                a_compositor_that_hangs_up_on_a_frame_ends_the_loop_with_an_error,
            ),
            (
                "the_compositor_refuses_each_request_a_strict_compositor_refuses",
                the_compositor_refuses_each_request_a_strict_compositor_refuses,
            ),
            (
                "a_touchpad_swipe_and_hold_reach_the_window_through_the_wire",
                a_touchpad_swipe_and_hold_reach_the_window_through_the_wire,
            ),
            (
                "a_gestures_global_without_holds_gives_the_window_none",
                a_gestures_global_without_holds_gives_the_window_none,
            ),
            #[cfg(all(debug_assertions, feature = "native-capture"))]
            (
                "touches_and_a_pinch_through_the_wire_are_recorded",
                touches_and_a_pinch_through_the_wire_are_recorded,
            ),
            #[cfg(all(debug_assertions, feature = "native-capture"))]
            (
                "a_pen_through_the_wire_is_recorded",
                a_pen_through_the_wire_is_recorded,
            ),
            #[cfg(all(debug_assertions, feature = "native-capture"))]
            (
                "a_key_through_the_wire_is_recorded",
                a_key_through_the_wire_is_recorded,
            ),
            (
                "each_portal_request_exports_the_window_and_releases_the_export_as_it_ends",
                each_portal_request_exports_the_window_and_releases_the_export_as_it_ends,
            ),
            (
                "a_compositor_without_an_exporter_names_no_portal_parent",
                a_compositor_without_an_exporter_names_no_portal_parent,
            ),
            (
                "a_window_shows_its_icon_at_the_sizes_the_compositor_prefers",
                a_window_shows_its_icon_at_the_sizes_the_compositor_prefers,
            ),
            (
                "a_compositor_without_icons_leaves_the_desktop_files_icon",
                a_compositor_without_icons_leaves_the_desktop_files_icon,
            ),
            (
                "a_window_asks_for_attention_with_a_token_that_names_no_input",
                a_window_asks_for_attention_with_a_token_that_names_no_input,
            ),
            (
                "a_hidden_window_is_shown_again_as_it_was_asked_to_be",
                a_hidden_window_is_shown_again_as_it_was_asked_to_be,
            ),
            (
                "a_window_opened_hidden_has_no_toplevel_until_it_is_shown",
                a_window_opened_hidden_has_no_toplevel_until_it_is_shown,
            ),
            (
                "a_window_shown_again_waits_for_nothing_it_drew_before",
                a_window_shown_again_waits_for_nothing_it_drew_before,
            ),
            (
                "an_owner_shown_again_is_the_parent_of_its_windows",
                an_owner_shown_again_is_the_parent_of_its_windows,
            ),
            (
                "an_owner_that_never_left_its_output_is_named_once_it_is_mapped",
                an_owner_that_never_left_its_output_is_named_once_it_is_mapped,
            ),
            (
                "a_fullscreen_window_is_shown_on_its_own_output",
                a_fullscreen_window_is_shown_on_its_own_output,
            ),
            (
                "a_maximized_window_is_held_to_its_own_size",
                a_maximized_window_is_held_to_its_own_size,
            ),
            (
                "a_window_hidden_and_shown_in_one_turn_stays_as_it_is",
                a_window_hidden_and_shown_in_one_turn_stays_as_it_is,
            ),
            (
                "a_window_shown_for_a_choice_comes_forward_with_the_token_of_it",
                a_window_shown_for_a_choice_comes_forward_with_the_token_of_it,
            ),
            (
                "a_window_keeps_its_output_from_idling",
                a_window_keeps_its_output_from_idling,
            ),
            (
                "the_desktops_bell_is_the_compositors",
                the_desktops_bell_is_the_compositors,
            ),
            (
                "a_reactive_configure_moves_the_page",
                popups::a_reactive_configure_moves_the_page,
            ),
            (
                "popup_done_reaches_the_route",
                popups::popup_done_reaches_the_route,
            ),
            (
                "a_submenu_is_a_popup_of_its_menu",
                popups::a_submenu_is_a_popup_of_its_menu,
            ),
            (
                "a_window_closes_its_popups_before_itself",
                popups::a_window_closes_its_popups_before_itself,
            ),
            (
                "a_press_on_the_surface_of_a_popup_is_its_input",
                popups::a_press_on_the_surface_of_a_popup_is_its_input,
            ),
            (
                "a_drag_over_a_popup_is_its_windows",
                popups::a_drag_over_a_popup_is_its_windows,
            ),
            (
                "a_drag_ends_with_its_seat",
                popups::a_drag_ends_with_its_seat,
            ),
            (
                "a_popup_is_drawn_at_the_scale_of_its_window",
                popups::a_popup_is_drawn_at_the_scale_of_its_window,
            ),
            (
                "a_press_on_a_popup_outlives_it",
                popups::a_press_on_a_popup_outlives_it,
            ),
            (
                "a_popup_that_panics_keeps_the_request_to_close",
                popups::a_popup_that_panics_keeps_the_request_to_close,
            ),
            (
                "an_old_shell_keeps_popups_in_the_window",
                popups::an_old_shell_keeps_popups_in_the_window,
            ),
            (
                "a_wayland_menu_a_key_opened_grabs_with_its_serial",
                popups::a_wayland_menu_a_key_opened_grabs_with_its_serial,
            ),
            (
                "a_wayland_menu_grabs_with_the_serial_of_its_press",
                popups::a_wayland_menu_grabs_with_the_serial_of_its_press,
            ),
            (
                "the_keys_of_a_menu_that_grabs_are_its_windows",
                popups::the_keys_of_a_menu_that_grabs_are_its_windows,
            ),
            (
                "one_menu_of_the_application_grabs",
                popups::one_menu_of_the_application_grabs,
            ),
            (
                "an_input_method_writes_on_a_popup",
                popups::an_input_method_writes_on_a_popup,
            ),
            (
                "a_popup_that_went_has_no_place",
                popups::a_popup_that_went_has_no_place,
            ),
            (
                "a_hidden_window_keeps_no_popup_asked_for_meanwhile",
                popups::a_hidden_window_keeps_no_popup_asked_for_meanwhile,
            ),
        ]
        .into_iter()
        .map(|(name, case)| {
            libtest_mimic::Trial::test(name, move || {
                case();
                Ok(())
            })
        })
        .collect();
        let conclusion = libtest_mimic::run(&arguments, trials);
        drop((theme, bus));
        conclusion.exit();
    }

    /// Name `directory`'s theme for the process, its path, its name and its
    /// size at scale one, and its session `bus`.
    #[expect(
        unsafe_code,
        reason = "the harness names its theme and its bus in the environment before any thread starts"
    )]
    fn name_session(directory: &std::path::Path, bus: Option<&PrivateBus>) {
        // SAFETY: `main` calls this first, before the process starts any
        // thread, so nothing reads or writes the environment meanwhile.
        unsafe {
            std::env::set_var("XCURSOR_PATH", directory);
            std::env::set_var("XCURSOR_THEME", THEME);
            std::env::set_var("XCURSOR_SIZE", "24");
            match bus {
                Some(bus) => std::env::set_var("DBUS_SESSION_BUS_ADDRESS", bus.address()),
                None => std::env::remove_var("DBUS_SESSION_BUS_ADDRESS"),
            }
        }
    }

    /// The images of the theme's arrow, as `(nominal size, side)`: a theme
    /// cursor is drawn at the window's scale rounded up, and its theme asked
    /// for 24 times that. At 2 it gives an image of 45 pixels, which 2 does
    /// not divide, as Adwaita's 64 is not divided by 3.
    const IMAGES: [(u32, u32); 3] = [(24, 24), (48, 45), (72, 72)];

    /// Write the theme: its arrow, under every name the default cursor goes
    /// by, as an Xcursor file of [`IMAGES`].
    fn write_theme(directory: &std::path::Path) {
        let cursors = directory.join(THEME).join("cursors");
        std::fs::create_dir_all(&cursors).expect("the theme's directory is made");
        let file = xcursor(&IMAGES);
        for name in ["default", "left_ptr", "arrow"] {
            std::fs::write(cursors.join(name), &file).expect("the theme's cursor is written");
        }
    }

    /// An Xcursor file of one square, opaque image per `(nominal, side)`,
    /// its hotspot in the middle.
    fn xcursor(images: &[(u32, u32)]) -> Vec<u8> {
        const IMAGE: u32 = 0xfffd_0002;
        const FILE_HEADER: u32 = 16;
        const IMAGE_HEADER: u32 = 36;
        let count = u32::try_from(images.len()).expect("a few images");
        let mut file = Vec::new();
        let word = |file: &mut Vec<u8>, value: u32| file.extend(value.to_le_bytes());
        file.extend(b"Xcur");
        word(&mut file, FILE_HEADER);
        word(&mut file, 0x0001_0000);
        word(&mut file, count);
        let mut position = FILE_HEADER + count * 12;
        for &(nominal, side) in images {
            word(&mut file, IMAGE);
            word(&mut file, nominal);
            word(&mut file, position);
            position += IMAGE_HEADER + side * side * 4;
        }
        for &(nominal, side) in images {
            for value in [
                IMAGE_HEADER,
                IMAGE,
                nominal,
                1,
                side,
                side,
                side / 2,
                side / 2,
                0,
            ] {
                word(&mut file, value);
            }
            for _ in 0..side * side {
                word(&mut file, 0xff00_0000);
            }
        }
        file
    }

    /// Ends the process with a message naming a step that did not return
    /// within [`PATIENCE`]: a call that blocks the owner thread cannot be
    /// bounded from that thread.
    struct Watchdog(#[expect(dead_code, reason = "dropping it disarms the watchdog")] Sender<()>);

    impl Watchdog {
        fn arm(step: &'static str) -> Self {
            let (disarm, armed) = std::sync::mpsc::channel::<()>();
            std::thread::spawn(move || {
                if armed.recv_timeout(PATIENCE) == Err(RecvTimeoutError::Timeout) {
                    eprintln!("{step} did not return within {PATIENCE:?}");
                    std::process::exit(101);
                }
            });
            Self(disarm)
        }
    }

    /// A compositor, the host on it, and one window.
    pub(crate) struct Session {
        pub(crate) window: Rc<dyn HostWindow>,
        pub(crate) handler: Rc<RecordingWindowHandler>,
        pub(crate) platform: WaylandPlatform,
        pub(crate) compositor: ScriptedCompositor,
    }

    impl Session {
        /// A compositor offering `offer`, the host on it, and a window of
        /// `options` on that.
        pub(crate) fn open(offer: Offer, options: WindowOptions) -> Self {
            let compositor = ScriptedCompositor::start(offer).expect("the compositor starts");
            let platform = {
                let _bound = Watchdog::arm("the host connecting to the compositor");
                WaylandPlatform::try_new_at(compositor.socket())
                    .expect("the host connects to the compositor")
            };
            let handler = RecordingWindowHandler::new();
            let window = {
                let _bound = Watchdog::arm("the window opening");
                platform
                    .open_window(options, Rc::clone(&handler) as _)
                    .expect("a window opens")
            };
            Self {
                window,
                handler,
                platform,
                compositor,
            }
        }

        /// Turn the loop until what the compositor heard satisfies `done`,
        /// bounded at [`PATIENCE`]: the compositor records a request when its
        /// thread reads it, which may be after the host's turn returns.
        pub(crate) fn heard_until(
            &self,
            what: &str,
            done: impl Fn(&ClientActivity) -> bool,
        ) -> ClientActivity {
            let deadline = Instant::now() + PATIENCE;
            loop {
                let client_activity = self.compositor.client_activity();
                if done(&client_activity) {
                    return client_activity;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for the compositor to hear {what}; it heard {client_activity:?}"
                );
                // The loop may have ended (a hang-up); the compositor's thread
                // still records.
                let _ = run_for(&self.platform, Duration::from_millis(5));
            }
        }

        /// Turn the loop, presenting a frame on each turn as a renderer
        /// would, until `done` holds, bounded at [`PATIENCE`].
        pub(crate) fn turn_until(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + PATIENCE;
            loop {
                run_for(&self.platform, Duration::from_millis(5)).expect("the loop turns");
                self.draw();
                if done(self) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {what}; the compositor heard {:?}",
                    self.compositor.client_activity()
                );
            }
        }

        /// Play `configure` and turn the loop until the window acknowledged
        /// it: the window carries a configure out, and publishes what it
        /// says, in the turn that acknowledges it.
        fn configure(&self, configure: Configure) {
            let sent = self.compositor.client_activity().configures.len();
            self.compositor.play(Step::Configure(configure));
            let client_activity = self.heard_until("the configure sent", |client_activity| {
                client_activity.configures.len() > sent
            });
            let serial = client_activity.configures[sent];
            self.turn_until("the configure acknowledged", |session| {
                session
                    .compositor
                    .client_activity()
                    .acknowledged
                    .contains(&serial)
            });
        }

        /// Present one frame, as the raster side does.
        fn draw(&self) {
            self.window
                .surface_target()
                .pre_present_notify(None, SwapChainStatistics::None);
            let _ = present(self.window.as_ref());
        }

        /// The window's scale, as its snapshot publishes it.
        fn scale(&self) -> Option<f64> {
            self.window
                .state()
                .metrics
                .map(|metrics| metrics.scale().get())
        }

        /// The cursor's scale as the host last showed it.
        fn cursor_scale(&self) -> Option<i32> {
            cursor_report(&self.platform).map(|cursor| cursor.scale)
        }

        /// The keys the window heard, in order.
        pub(crate) fn keys(&self) -> Vec<KeyState> {
            self.handler
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    HandlerCall::Input(PlatformInput::Keyboard(key)) => Some(key.state),
                    _ => None,
                })
                .collect()
        }
    }

    /// The portal parent the session's window answers one request, once the
    /// compositor named the export.
    fn portal_parent(session: &Session) -> PortalParent {
        let mut request = PortalParentRequest::ask(session.window.as_ref());
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(parent) = request.answer() {
                return parent;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the export's handle; the compositor heard {:?}",
                session.compositor.client_activity()
            );
            run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
        }
    }

    /// A window opened with an owner is the owner's transient to the compositor,
    /// which keeps it above the owner, and a window without one names none.
    fn an_owned_window_names_its_owner_to_the_compositor() {
        let session = Session::open(
            Offer::default(),
            WindowOptions::default().title("the owner"),
        );
        session.turn_until("the owner's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        assert_eq!(
            session.compositor.client_activity().owned,
            0,
            "the owner has none"
        );
        let owned = session
            .platform
            .open_window(
                WindowOptions::default()
                    .title("owned")
                    .owner(Some(session.window.id())),
                RecordingWindowHandler::new() as _,
            )
            .expect("an owned window opens");
        session.heard_until("the owned window's parent", |client_activity| {
            client_activity.owned == 1
        });
        owned.close_for_cleanup();
        run_for(&session.platform, Duration::from_millis(50))
            .expect("the connection is still open");
    }

    /// Every portal request exports the window anew (`xdg-foreign`) and is
    /// answered with the compositor's handle; the export lives while the
    /// request holds its parent and is destroyed when the request lets it go,
    /// so no handle names the window between requests. The window's close
    /// destroys the export a request still holds, and a closed window is
    /// exported for nobody.
    fn each_portal_request_exports_the_window_and_releases_the_export_as_it_ends() {
        let session = Session::open(
            Offer::default().exporter(),
            WindowOptions::default().title("exported"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        assert_eq!(
            session.compositor.client_activity().exports,
            0,
            "the window is not exported before a request asks"
        );

        let first = portal_parent(&session);
        assert_eq!(first.as_str(), "wayland:flui-export-1");
        let second = portal_parent(&session);
        assert_eq!(second.as_str(), "wayland:flui-export-2");
        assert_eq!(
            session.compositor.client_activity().exported,
            ["flui-export-1", "flui-export-2"],
            "each request holds an export of its own"
        );

        drop(first);
        session.heard_until("the first export's release", |client_activity| {
            client_activity.exported == ["flui-export-2"]
        });
        drop(second);
        session.heard_until("the second export's release", |client_activity| {
            client_activity.exported.is_empty()
        });

        // A request still holding its parent when the window closes loses
        // the export with the window.
        let held = portal_parent(&session);
        assert_eq!(held.as_str(), "wayland:flui-export-3");
        session.window.close_for_cleanup();
        session.heard_until("the closed window's export released", |client_activity| {
            client_activity.exported.is_empty()
        });
        drop(held);
        assert!(
            portal_parent(&session).is_none(),
            "a closed window names no parent"
        );
        assert_eq!(
            session.compositor.client_activity().exports,
            3,
            "and is not exported"
        );
    }

    /// The changes of its surface the window's handler heard of, in order.
    fn surface_changes(session: &Session) -> Vec<SurfaceChange> {
        (session.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::SurfaceChanged(change) => Some(change),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn apply(session: &Session, command: WindowCommand) {
        let said = format!("{command:?}");
        (session.window.admit_and_apply(command))
            .unwrap_or_else(|refused| panic!("{said} was refused: {refused:?}"));
    }

    /// A window that hides destroys its toplevel once its handler let go of its
    /// swap chain, and no request reaches the compositor for it meanwhile. Shown
    /// again, it is a toplevel with all it was asked to be before and since: its
    /// title, its limits, its icon and its mode, a mode still on its way
    /// included. A portal is given no parent of a hidden window, and an export
    /// another request holds goes with the toplevel it names.
    fn a_hidden_window_is_shown_again_as_it_was_asked_to_be() {
        use flui_platform::WindowMode::{Fullscreen, Maximized, Normal};

        let session = Session::open(
            Offer::default().exporter().frames().toplevel_icons([16]),
            WindowOptions::default().title("before"),
        );
        session.turn_until("the first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let exported = portal_parent(&session);
        apply(
            &session,
            WindowCommand::SetIcon(Some(picture(16, [255; 4]))),
        );
        session.turn_until("the icon", |session| {
            !session.compositor.client_activity().icon.is_empty()
        });
        let size = session.window.state().content_size;
        let framed = |session: &Session| {
            (session.compositor.client_activity().toplevel).map(|asked| asked.framed)
        };
        assert_eq!(framed(&session), Some(Some(true)), "a system title bar");
        // The compositor never answers this one.
        apply(&session, WindowCommand::SetMode(Maximized));
        assert_eq!(session.window.state().mode, Normal);
        let configures = session.compositor.client_activity().acknowledged.len();
        session.handler.take_calls();

        apply(&session, WindowCommand::Hide);
        let state = session.window.state();
        assert!(!state.visible && !state.is_seen(), "{state:?}");
        let client_activity = session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        assert_eq!(surface_changes(&session), [SurfaceChange::Release]);
        assert!(
            client_activity.exported.is_empty(),
            "no export outlives its toplevel"
        );
        assert!(portal_parent(&session).is_none(), "nothing to name");
        drop(exported);
        let state = session.window.state();
        assert_eq!(state.mode, Maximized, "it is shown in the mode asked for");
        assert!(!state.occluded && !state.visible, "{state:?}");

        let limits =
            SizeConstraints::try_new(Some(Size::new(210.0, 120.0)), None).expect("finite limits");
        let frames = client_activity.frames;
        session.handler.take_calls();
        apply(&session, WindowCommand::SetTitle("since".to_owned()));
        apply(
            &session,
            WindowCommand::SetFrame(flui_platform::WindowFrame::None),
        );
        apply(&session, WindowCommand::SetConstraints(limits));
        apply(&session, WindowCommand::SetMode(Fullscreen));
        assert_eq!(session.window.state().mode, Fullscreen);
        apply(&session, WindowCommand::SetMode(Normal));
        assert_eq!(
            session.window.state().content_size,
            size,
            "the size it had before"
        );
        apply(&session, WindowCommand::SetMode(Maximized));
        session.window.request_redraw();
        for _ in 0..20 {
            run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
            session.draw();
        }
        let client_activity = session.compositor.client_activity();
        assert_eq!(
            (client_activity.frames, client_activity.toplevels),
            (frames, 1),
            "{client_activity:?}"
        );
        assert!(
            !(session.handler.calls().iter())
                .any(|call| matches!(call, HandlerCall::FrameRequested(_))),
            "a hidden window is asked for no frame"
        );

        apply(&session, WindowCommand::Show);
        assert!(session.window.state().visible);
        session.turn_until("a frame of the new toplevel", |session| {
            session.compositor.client_activity().frames > frames
        });
        assert_eq!(surface_changes(&session), [SurfaceChange::Rebuild]);
        let client_activity = session.compositor.client_activity();
        let toplevel = client_activity.toplevel.expect("a toplevel");
        assert_eq!(toplevel.title.as_deref(), Some("since"));
        assert!(toplevel.app_id.is_some_and(|id| !id.is_empty()));
        assert!(toplevel.maximized && !toplevel.fullscreen);
        assert_eq!(toplevel.min_size.0, 210);
        assert_eq!(
            toplevel.framed,
            Some(false),
            "the window draws its own frame"
        );
        assert_eq!(
            shown(&session.compositor.client_activity()),
            [(16, 1, u32::MAX)]
        );
        assert_eq!(client_activity.toplevels, 2);
        assert!(client_activity.acknowledged.len() > configures);
        assert_eq!(client_activity.errors, []);
    }

    /// A window opened hidden is no toplevel, so no compositor maps it, and
    /// takes commands all the same. Its handler has made no swap chain it was
    /// told to let go of, and is told to make none.
    fn a_window_opened_hidden_has_no_toplevel_until_it_is_shown() {
        let session = Session::open(
            Offer::default(),
            WindowOptions::default().title("hidden").visible(false),
        );
        assert!(!session.window.state().visible);
        apply(&session, WindowCommand::SetTitle("shown".to_owned()));
        session.window.request_redraw();
        run_for(&session.platform, Duration::from_millis(100)).expect("the loop turns");
        let client_activity = session.compositor.client_activity();
        assert_eq!(
            (client_activity.toplevels, client_activity.frames),
            (0, 0),
            "{client_activity:?}"
        );

        apply(&session, WindowCommand::Show);
        session.turn_until("the first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let client_activity = session.compositor.client_activity();
        let title = client_activity.toplevel.and_then(|toplevel| toplevel.title);
        assert_eq!(title.as_deref(), Some("shown"));
        assert_eq!(surface_changes(&session), []);
        assert_eq!(client_activity.errors, []);
    }

    /// The frame callback of a commit made before the window hid is not waited
    /// for once it is shown, and is no word that the compositor shows it: its
    /// first frame starts as its first configure comes.
    fn a_window_shown_again_waits_for_nothing_it_drew_before() {
        let session = Session::open(
            Offer::default().withhold_frame_callbacks(),
            WindowOptions::default().title("unanswered"),
        );
        session.turn_until("the first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        apply(&session, WindowCommand::Hide);
        session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        session.handler.take_calls();
        let configures = session.compositor.client_activity().configures.len();
        apply(&session, WindowCommand::Show);
        let asked = Instant::now();
        while !(session.handler.calls().iter())
            .any(|call| matches!(call, HandlerCall::FrameRequested(_)))
        {
            run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
            assert!(asked.elapsed() < PATIENCE, "no frame was asked for");
        }
        assert!(
            asked.elapsed() < Duration::from_millis(500),
            "the frame waited {:?} for one drawn before",
            asked.elapsed()
        );
        assert!(session.compositor.client_activity().configures.len() > configures);
        // The compositor answers late, for a commit of the hidden window.
        session.compositor.play(Step::WithholdFrameCallbacks(false));
        run_for(&session.platform, Duration::from_millis(100)).expect("the loop turns");
        let report = compositor_report(session.window.as_ref()).expect("a Wayland window");
        assert!(
            report.toplevel && !report.shown,
            "the callbacks answered were the hidden window's: {report:?}"
        );
        assert_eq!(session.compositor.client_activity().errors, []);
    }

    /// The compositor forgets who owns a window as the owner's toplevel goes:
    /// the owner shown again is named again, once it is mapped.
    fn an_owner_shown_again_is_the_parent_of_its_windows() {
        let session = Session::open(Offer::default(), WindowOptions::default().title("owner"));
        session.turn_until("the owner's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        apply(&session, WindowCommand::Hide);
        session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        let owned = session
            .platform
            .open_window(
                WindowOptions::default()
                    .title("owned")
                    .owner(Some(session.window.id())),
                RecordingWindowHandler::new() as _,
            )
            .expect("an owned window opens");
        run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
        assert_eq!(
            session.compositor.client_activity().owned,
            0,
            "its owner is hidden"
        );
        apply(&session, WindowCommand::Show);
        session.turn_until("the owned window's parent", |session| {
            session.compositor.client_activity().owned == 1
        });
        owned.close_for_cleanup();
        run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
        assert_eq!(session.compositor.client_activity().errors, []);
    }

    /// The owner is named again only once it is mapped: a compositor that never told
    /// it that it left its output, as sway does not, has not mapped it by its first
    /// configure.
    fn an_owner_that_never_left_its_output_is_named_once_it_is_mapped() {
        let session = Session::open(Offer::default(), WindowOptions::default().title("owner"));
        session.compositor.play(Step::Enter(0));
        session.turn_until("the owner on its output", |session| {
            compositor_report(session.window.as_ref())
                .is_some_and(|report| report.shown && report.outputs.len() == 1)
        });
        apply(&session, WindowCommand::Hide);
        session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        let owned = session
            .platform
            .open_window(
                WindowOptions::default()
                    .title("owned")
                    .owner(Some(session.window.id())),
                RecordingWindowHandler::new() as _,
            )
            .expect("an owned window opens");
        apply(&session, WindowCommand::Show);
        session.turn_until("the owned window's parent", |session| {
            session.compositor.client_activity().owned == 1
        });
        owned.close_for_cleanup();
        run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
        assert_eq!(session.compositor.client_activity().errors, []);
    }

    /// A window opened hidden to be fullscreen on a display is so on that one once
    /// it is shown, and one hidden as it covered an output covers that one again.
    fn a_fullscreen_window_is_shown_on_its_own_output() {
        let outputs = [
            OutputOffer::new(1920, 1080, 1),
            OutputOffer::new(2560, 1440, 2),
        ];
        let session = Session::open(
            Offer::default().outputs(outputs),
            WindowOptions::default().title("another"),
        );
        let second = |session: &Session| {
            let snapshot = session.platform.display_snapshot().ok()?;
            (snapshot.displays().iter())
                .find(|display| display.scale_factor.get() == 2.0)
                .cloned()
        };
        session.turn_until("both outputs in the snapshot", |session| {
            second(session).is_some()
        });
        let display = second(&session).expect("just seen");
        let at = WindowPosition::try_new(display.id, display.bounds.usable().origin())
            .expect("a finite point");
        let fullscreen_on = |session: &Session| {
            let client_activity = session.compositor.client_activity();
            client_activity
                .toplevel
                .filter(|toplevel| toplevel.fullscreen)
                .map(|toplevel| toplevel.fullscreen_on)
        };
        let handler = RecordingWindowHandler::new();
        let window = session
            .platform
            .open_window(
                WindowOptions::default()
                    .title("covering")
                    .visible(false)
                    .mode(flui_platform::WindowMode::Fullscreen)
                    .position(Some(at)),
                Rc::clone(&handler) as _,
            )
            .expect("a window opens");
        let covering = Session {
            window,
            handler,
            ..session
        };
        assert_eq!(fullscreen_on(&covering), None, "it is hidden");
        apply(&covering, WindowCommand::Show);
        covering.turn_until("the window on the second output", |session| {
            fullscreen_on(session) == Some(Some(1))
        });
        let hidden_and_shown = || {
            covering.configure(Configure::default().state(ToplevelState::Fullscreen));
            covering.turn_until("the window fullscreen", |session| {
                session.window.state().mode == flui_platform::WindowMode::Fullscreen
            });
            apply(&covering, WindowCommand::Hide);
            covering.heard_until("the toplevel's end", |client_activity| {
                client_activity.toplevel.is_none()
            });
            apply(&covering, WindowCommand::Show);
            covering.turn_until("the window on the second output again", |session| {
                fullscreen_on(session) == Some(Some(1))
            });
        };
        // Before the compositor said where it is, then after it said the first
        // output too, and that it left none.
        hidden_and_shown();
        // Hidden on its way to cover the output it is on.
        covering.configure(Configure::default());
        covering.compositor.play(Step::Enter(1));
        covering.turn_until("the window's output", |session| {
            compositor_report(session.window.as_ref())
                .is_some_and(|report| report.outputs.len() == 1)
        });
        apply(
            &covering,
            WindowCommand::SetMode(flui_platform::WindowMode::Fullscreen),
        );
        apply(&covering, WindowCommand::Hide);
        covering.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        apply(&covering, WindowCommand::Show);
        covering.turn_until("the output it was on", |session| {
            fullscreen_on(session) == Some(Some(1))
        });
        hidden_and_shown();
        covering.compositor.play(Step::Enter(0));
        covering.compositor.play(Step::Enter(1));
        covering.turn_until("the window's outputs", |session| {
            compositor_report(session.window.as_ref())
                .is_some_and(|report| report.outputs.len() == 2)
        });
        hidden_and_shown();
        assert_eq!(covering.compositor.client_activity().errors, []);
    }

    /// A window that is not resizable is held to its own size, not to the one the
    /// compositor gives it while it is maximized: shown again, or told so, in that
    /// mode.
    fn a_maximized_window_is_held_to_its_own_size() {
        let session = Session::open(
            Offer::default(),
            WindowOptions::default()
                .title("fixed")
                .size(
                    flui_platform::WindowExtent::try_new(Size::new(400.0, 300.0))
                        .expect("an extent"),
                )
                .resizable(false),
        );
        let limits = |session: &Session| {
            (session.compositor.client_activity().toplevel)
                .map(|asked| (asked.min_size, asked.max_size))
        };
        session.turn_until("the first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let own = limits(&session).expect("a toplevel");
        assert_eq!(own.0, own.1, "both ways");
        assert_eq!(own.0.0, 400);
        session.compositor.play(Step::Configure(
            Configure::default()
                .size(1920, 1080)
                .state(ToplevelState::Maximized),
        ));
        session.turn_until("the maximized size", |session| {
            session.window.state().content_size.width() == 1920.0
        });
        apply(&session, WindowCommand::SetResizable(true));
        session.turn_until("no limits", |session| {
            limits(session) == Some(((0, 0), (0, 0)))
        });
        apply(&session, WindowCommand::SetResizable(false));
        session.turn_until("the limits told while it is maximized", |session| {
            limits(session) == Some(own)
        });
        apply(&session, WindowCommand::Hide);
        session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        apply(&session, WindowCommand::Show);
        session.turn_until("the toplevel's limits", |session| {
            (session.compositor.client_activity().toplevel).is_some_and(|asked| asked.maximized)
                && limits(session) == Some(own)
        });
        assert_eq!(session.compositor.client_activity().errors, []);
    }

    /// Hidden and shown within one turn, the window stays the toplevel it is.
    fn a_window_hidden_and_shown_in_one_turn_stays_as_it_is() {
        let session = Session::open(Offer::default(), WindowOptions::default().title("twice"));
        session.turn_until("the first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        apply(&session, WindowCommand::Hide);
        apply(&session, WindowCommand::Show);
        run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
        assert_eq!(session.compositor.client_activity().toplevels, 1);
        assert_eq!(surface_changes(&session), []);
    }

    /// Where the compositor offers no exporter, a request is answered at once
    /// with no window, and the portal shows its dialog unattached.
    fn a_compositor_without_an_exporter_names_no_portal_parent() {
        let session = Session::open(Offer::default(), WindowOptions::default().title("plain"));
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        assert!(portal_parent(&session).is_none());
    }

    /// A picture `side` pixels wide of one colour, straight alpha.
    fn picture(side: u16, pixel: [u8; 4]) -> WindowIcon {
        let pixels = pixel.repeat(usize::from(side).pow(2));
        IconImage::try_new(side, pixels)
            .expect("a square of pixels")
            .into()
    }

    /// The icon the compositor shows, as (side, scale, first pixel).
    fn shown(client_activity: &ClientActivity) -> Vec<(i32, i32, u32)> {
        client_activity
            .icon
            .iter()
            .map(|picture| (picture.side, picture.scale, picture.first_pixel))
            .collect()
    }

    /// A window shows its icon with its first frame, and another or none as
    /// soon as it is told: each size the compositor prefers, for displays at
    /// scale one and two, premultiplied. With a viewport the change is a
    /// commit of its own; without one it is the next frame's.
    fn a_window_shows_its_icon_at_the_sizes_the_compositor_prefers() {
        // Red at half alpha, and opaque blue.
        const RED: u32 = 0x8080_0000;
        const BLUE: u32 = 0xff00_00ff;
        let at_each_size = |pixel: u32| {
            vec![
                (32, 1, pixel),
                (64, 2, pixel),
                (64, 1, pixel),
                (128, 2, pixel),
            ]
        };
        for viewporter in [true, false] {
            let session = Session::open(
                Offer::default()
                    .toplevel_icons([32, 64])
                    .viewporter(viewporter),
                WindowOptions::default()
                    .title("an icon")
                    .icon(Some(picture(512, [255, 0, 0, 128]))),
            );
            assert!(
                session
                    .window
                    .state()
                    .capabilities
                    .sets_icon()
                    .is_available()
            );
            session.turn_until("the window's first frame", |session| {
                session.compositor.client_activity().frames > 0
            });
            assert_eq!(
                shown(&session.compositor.client_activity()),
                at_each_size(RED)
            );

            for (icon, expected) in [
                (Some(picture(512, [0, 0, 255, 255])), at_each_size(BLUE)),
                (None, Vec::new()),
            ] {
                session
                    .window
                    .admit_and_apply(WindowCommand::SetIcon(icon))
                    .expect("the compositor takes icons");
                if viewporter {
                    session.heard_until("the icon with no frame drawn", |client_activity| {
                        shown(client_activity) == expected
                    });
                } else {
                    session.turn_until("the icon with the next frame", |session| {
                        shown(&session.compositor.client_activity()) == expected
                    });
                }
            }
            assert_eq!(session.compositor.client_activity().errors, []);
        }
    }

    /// A window that asks for its user hands back a token that names no input,
    /// which the compositor marks it by; the activation it asks for names the
    /// last one, and before any input it is such a request itself. One whose
    /// token the compositor has not answered yet is taken back, or serves the
    /// request that follows. A window the user is in asks for nothing.
    ///
    /// Red-check: name the last input for both; hand back the token of a
    /// request that was taken back; ask for a token of its own with an
    /// activation that names no input.
    /// ```diff linux
    /// src/window/linux/wayland/toplevel.rs
    /// -!needs_token || self.ask_for_token(TokenPurpose::Attention, None)
    /// +!needs_token || self.ask_for_token(TokenPurpose::Attention, self.last_input.latest())
    /// ```
    /// ```diff linux
    /// src/window/linux/wayland/activation.rs
    /// -TokenPurpose::Attention if self.asks_attention => self.attention = Some(token),
    /// +TokenPurpose::Attention => self.attention = Some(token),
    /// ```
    /// ```diff linux
    /// src/window/linux/wayland/toplevel.rs
    /// -None => self.ask_attention(true),
    /// +None => self.ask_for_token(TokenPurpose::Activation, None),
    /// ```
    fn a_window_asks_for_attention_with_a_token_that_names_no_input() {
        let session = Session::open(
            Offer::default()
                .seat(7)
                .activation()
                .first_configure(Some(Configure::default())),
            WindowOptions::default().title("behind"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let ask = |command| {
            session
                .window
                .admit_and_apply(command)
                .expect("the compositor takes activation requests");
        };
        let once = || WindowCommand::RequestAttention(Some(Attention::Once));
        let hears = |what, activations: &[bool]| {
            session.heard_until(what, |client_activity| {
                client_activity.activations == activations
            });
        };

        ask(WindowCommand::Activate);
        ask(WindowCommand::RequestAttention(None));
        ask(once());
        hears("an activation taken back, and a request", &[false]);

        session.compositor.play(Step::KeyboardEnter);
        session.configure(Configure::default().state(ToplevelState::Activated));
        ask(once());
        session.configure(Configure::default());
        ask(WindowCommand::RequestAttention(Some(Attention::UntilSeen)));
        hears("the request of a window behind", &[false, false]);

        ask(once());
        ask(WindowCommand::RequestAttention(None));
        ask(WindowCommand::Activate);
        hears("the activation alone", &[false, false, true]);
        ask(WindowCommand::Activate);
        hears("nothing between the two", &[false, false, true, true]);
    }

    /// A window shown as the user chose something beside the clock comes to the front
    /// with the token the desktop gave for that, once: the application is told to show
    /// it and to activate it, and asks for no token of its own.
    ///
    /// Red-check: drop `come_forward` from the show or from the activation.
    /// ```diff linux
    /// src/window/linux/wayland/toplevel.rs
    ///  if !self.visible.replace(shows) && shows {
    /// -    self.come_forward();
    /// ```
    /// ```diff linux
    /// src/window/linux/wayland/toplevel.rs
    /// -if self.come_forward() {
    /// +if false {
    /// ```
    fn a_window_shown_for_a_choice_comes_forward_with_the_token_of_it() {
        let session = Session::open(
            Offer::default()
                .activation()
                .first_configure(Some(Configure::default())),
            WindowOptions::default().title("in the background"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let way_back = WayBack::default();
        session.platform.keep_way_back(way_back.clone());
        let choose = |token: &str| {
            let until = web_time::Instant::now() + Duration::from_secs(10);
            way_back.may_come_forward(ForwardToken::Activation(token.to_owned()), until);
        };
        apply(&session, WindowCommand::Hide);
        session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        choose("chosen");
        apply(&session, WindowCommand::Show);
        apply(&session, WindowCommand::Activate);
        // Handed back with the first frame the compositor shows.
        session.turn_until("the token of the choice", |session| {
            session.compositor.client_activity().given_tokens == ["chosen"]
        });
        assert_eq!(session.compositor.client_activity().activations, [false; 0]);

        // Of a window that is shown already.
        choose("again");
        apply(&session, WindowCommand::Activate);
        session.heard_until("the token of the next choice", |client_activity| {
            client_activity.given_tokens == ["chosen", "again"]
        });
        apply(&session, WindowCommand::Activate);
        session.heard_until("a request of its own", |client_activity| {
            client_activity.activations == [false]
        });
        assert_eq!(
            session.compositor.client_activity().given_tokens.len(),
            2,
            "once each"
        );

        // The show alone brings a hidden window forward.
        apply(&session, WindowCommand::Hide);
        session.heard_until("the toplevel's end", |client_activity| {
            client_activity.toplevel.is_none()
        });
        choose("third");
        apply(&session, WindowCommand::Show);
        session.turn_until("the token of the show", |session| {
            session.compositor.client_activity().given_tokens == ["chosen", "again", "third"]
        });
    }

    /// An alert is the compositor's bell where it has one, which rings no more
    /// once the loop ended; a compositor without one gives the application
    /// none.
    fn the_desktops_bell_is_the_compositors() {
        use flui_native::testing::app::AppLog;

        for (offer, rings) in [(Offer::default().bell(), 2), (Offer::default(), 0)] {
            let compositor = ScriptedCompositor::start(offer).expect("the compositor starts");
            let platform = WaylandPlatform::try_new_at(compositor.socket())
                .expect("the host connects to the compositor");
            let kept: Rc<RefCell<Option<Bell>>> = Rc::default();
            let log = AppLog::new();
            let keep = Rc::clone(&kept);
            log.bootstrap(move |owner| {
                if let Some(bell) = owner.bell() {
                    bell.ring();
                    bell.ring();
                    keep.replace(Some(bell));
                }
                // In the turn of the bell: what rang is sent before the loop ends.
                let _ = owner.proxy().request_quit();
                Ok(())
            });
            Box::new(platform)
                .run(Rc::clone(&log) as _)
                .expect("the run ends");
            let bell = kept.take();
            assert_eq!(bell.is_some(), rings > 0, "the bell the compositor offers");
            eventually("the compositor hears every ring", PATIENCE, || {
                (compositor.client_activity().bells == rings).then_some(())
            });
            if let Some(bell) = bell {
                eventually("the bell keeps no connection open", PATIENCE, || {
                    (compositor.client_activity().clients == 0).then_some(())
                });
                bell.ring();
                hold_for(Duration::from_millis(50));
                assert_eq!(
                    compositor.client_activity().bells,
                    rings,
                    "rung after the loop ended"
                );
            }
            assert_eq!(compositor.client_activity().errors, []);
        }
    }

    /// A window keeps its screen on by one inhibitor on its surface, however
    /// often it is told to, and the inhibitor goes at the window's word or
    /// with the window. A compositor without the protocol leaves the screen to
    /// the desktop's session, which the window says.
    ///
    /// Red-check: keep the inhibitor past the close.
    /// ```diff linux
    /// src/window/linux/wayland/toplevel.rs
    /// -failure.contain(|| self.screen_on.let_go());
    /// ```
    fn a_window_keeps_its_output_from_idling() {
        let lit = |session: &Session| session.window.state().capabilities.keeps_screen_on();
        let session = Session::open(
            Offer::default().idle_inhibit(),
            WindowOptions::default().title("a film"),
        );
        assert_eq!(lit(&session), WindowCapability::Native);
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let keep = |on| {
            session
                .window
                .admit_and_apply(WindowCommand::KeepScreenOn(on))
                .expect("the compositor inhibits idling");
            let expected = u32::from(on);
            session.heard_until("the inhibitor", |client_activity| {
                client_activity.inhibitors == expected
            });
        };
        for on in [true, true, false, true] {
            keep(on);
        }
        session
            .window
            .admit_and_apply(WindowCommand::Close)
            .expect("the window closes");
        session.heard_until("no inhibitor of a closed window", |client_activity| {
            client_activity.inhibitors == 0
        });
        assert_eq!(session.compositor.client_activity().errors, []);
        drop(session);

        // A compositor that inhibits nothing leaves it to the desktop's session.
        let without = Session::open(Offer::default(), WindowOptions::default().title("a film"));
        assert_eq!(lit(&without), WindowCapability::Emulated);
        let Some(desktop) = Capability::DbusDaemon.offered(SessionSaver::serve()) else {
            return;
        };
        for (command, heard) in [
            (WindowCommand::KeepScreenOn(true), 1),
            (WindowCommand::Close, 2),
        ] {
            without
                .window
                .admit_and_apply(command)
                .expect("the session is asked");
            without.turn_until("the desktop's session to hear of it", |_| {
                desktop.heard().len() == heard
            });
        }
        assert_eq!(desktop.heard()[1], "uninhibit 1");
    }

    /// A compositor that takes no icons (`xdg-toplevel-icon`) shows its desktop
    /// entry's: a window with one opens all the same, says it cannot set it,
    /// and refuses to.
    fn a_compositor_without_icons_leaves_the_desktop_files_icon() {
        let icon = picture(32, [255; 4]);
        let session = Session::open(
            Offer::default(),
            WindowOptions::default()
                .title("no icon")
                .icon(Some(icon.clone())),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        assert!(
            !session
                .window
                .state()
                .capabilities
                .sets_icon()
                .is_available()
        );
        let refused = session
            .window
            .admit_and_apply(WindowCommand::SetIcon(Some(icon)));
        assert!(refused.is_err(), "{refused:?}");
    }

    /// A window asked for larger than the compositor's bounds opens within
    /// them: the configure that leaves the size to it comes after
    /// `configure_bounds` (`xdg_wm_base` version 4).
    fn a_window_opens_within_the_compositors_bounds() {
        let offer = Offer::default().shell(4).first_configure(Some(
            Configure::default()
                .bounds(1366, 740)
                .state(ToplevelState::Activated),
        ));
        let session = Session::open(
            offer,
            WindowOptions::default().title("bounded").size(
                flui_platform::WindowExtent::try_new(Size::new(1600.0, 1000.0)).expect("an extent"),
            ),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        assert_eq!(
            session.window.state().content_size.get(),
            Size::new(1366.0, 740.0),
            "the window opened within the bounds"
        );
        assert_eq!(
            session.compositor.client_activity().buffer,
            Some((1366, 740)),
            "its first frame is the bounded size"
        );
    }

    /// The modifiers a compositor tells a window the pointer is over, and the
    /// keyboard is not in, are those of its clicks: `wl_keyboard.modifiers`
    /// with no `enter` before it holds until the next one, so Ctrl held over
    /// a window in the background zooms and picks as it does in front.
    fn a_modifier_reaches_the_pointer_of_a_window_without_the_keyboard() {
        const CONTROL: u32 = 1 << 2;
        let session = Session::open(
            Offer::default().seat(7),
            WindowOptions::default().title("in the background"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let presses = |session: &Session| -> Vec<Modifiers> {
            (session.handler.inputs().into_iter())
                .filter_map(|input| match input {
                    PlatformInput::Pointer(PointerEvent::Down(press)) => Some(press.modifiers),
                    _ => None,
                })
                .collect()
        };
        session
            .compositor
            .play(Step::PointerEnter { x: 20.0, y: 20.0 });
        for (count, depressed) in [(1, CONTROL), (2, 0)] {
            session.compositor.play(Step::Modifiers(depressed));
            for down in [true, false] {
                session.compositor.play(Step::PointerButton { down });
            }
            session.turn_until("the press", |session| presses(session).len() >= count);
        }
        assert_eq!(
            presses(&session),
            [Modifiers::CONTROL, Modifiers::NONE],
            "Ctrl is held for the first click, and let go before the second"
        );
    }

    /// A theme cursor over a window is drawn again when the window's scale
    /// changes, for the new scale: at 1 the theme's 24-pixel image, at 3
    /// its 72-pixel one at buffer scale 3.
    fn a_theme_cursor_is_drawn_again_when_its_window_changes_scale() {
        let session = Session::open(
            Offer::default().seat(7),
            WindowOptions::default().title("a cursor"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        session
            .compositor
            .play(Step::PointerEnter { x: 20.0, y: 20.0 });
        session.turn_until("a cursor at scale 1", |session| {
            session.cursor_scale() == Some(1)
        });
        session.compositor.play(Step::PreferBufferScale(3));
        session.turn_until("a cursor at scale 3", |session| {
            session.cursor_scale() == Some(3)
        });
        let cursor = session
            .heard_until("a cursor buffer at scale 3", |client_activity| {
                client_activity.cursor.iter().any(|image| image.scale == 3)
            })
            .cursor;
        let last = cursor.last().expect("a cursor buffer was committed");
        assert_eq!(
            (last.size, last.scale, last.destination),
            ((72, 72), 3, None),
            "the cursor drawn again for scale 3; every cursor buffer: {cursor:?}"
        );
        assert_eq!(cursor[0].size, (24, 24), "first drawn for scale 1");
    }

    /// A theme cursor whose image its scale does not divide (45 pixels at
    /// 2) goes on its surface through a viewport at buffer scale one, so a
    /// compositor that holds cursor buffers to the buffer-scale rule
    /// (`wl_surface.invalid_size`, which ends the connection) keeps the
    /// connection open.
    fn a_theme_cursor_its_scale_does_not_divide_goes_through_a_viewport() {
        let session = Session::open(
            Offer::default().seat(7),
            WindowOptions::default().title("an odd cursor"),
        );
        session.compositor.play(Step::PreferBufferScale(2));
        session.turn_until("the window's first frame at scale 2", |session| {
            session.compositor.client_activity().frames > 0 && session.scale() == Some(2.0)
        });
        session
            .compositor
            .play(Step::PointerEnter { x: 20.0, y: 20.0 });
        session.turn_until("a cursor at scale 2", |session| {
            session.cursor_scale() == Some(2)
        });
        let client_activity =
            session.heard_until("the cursor buffer for scale 2", |client_activity| {
                client_activity
                    .cursor
                    .iter()
                    .any(|image| image.destination.is_some())
            });
        assert_eq!(
            client_activity.errors,
            [],
            "the compositor posted no protocol error"
        );
        let last = client_activity
            .cursor
            .last()
            .expect("a cursor buffer was committed");
        assert_eq!(
            (last.size, last.scale, last.destination),
            ((45, 45), 1, Some((23, 23))),
            "the 45-pixel image at buffer scale one through a 23-point viewport"
        );
        run_for(&session.platform, Duration::from_millis(50))
            .expect("the connection is still open");
    }

    impl Session {
        /// The touchpad holds and swipes the window heard, in order.
        fn touchpad(&self) -> Vec<String> {
            self.handler
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    HandlerCall::Input(PlatformInput::Pointer(PointerEvent::TouchpadHold(
                        hold,
                    ))) => Some(format!("hold {:?}", hold.phase)),
                    HandlerCall::Input(PlatformInput::Pointer(PointerEvent::TouchpadSwipe(
                        swipe,
                    ))) => Some(match swipe.phase {
                        TouchpadSwipePhase::Update(travel) => format!(
                            "swipe {} travel ({}, {})",
                            swipe.fingers,
                            travel.get().dx,
                            travel.get().dy
                        ),
                        phase => format!("swipe {} {phase:?}", swipe.fingers),
                    }),
                    _ => None,
                })
                .collect()
        }

        /// The last touchpad hold and swipe availability the window heard.
        fn touchpad_availability(&self) -> Option<(Availability, Availability)> {
            self.handler
                .calls()
                .into_iter()
                .rev()
                .find_map(|call| match call {
                    HandlerCall::Input(PlatformInput::Capabilities(capabilities)) => {
                        Some((capabilities.touchpad_hold(), capabilities.touchpad_swipe()))
                    }
                    _ => None,
                })
        }

        /// Every pointer event the window was delivered, in order.
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        fn pointer_events(&self) -> Vec<PointerEvent> {
            self.handler
                .inputs()
                .into_iter()
                .filter_map(|input| match input {
                    PlatformInput::Pointer(event) => Some(event),
                    _ => None,
                })
                .collect()
        }

        /// The contacts the window was delivered, as [`contact_line`] spells
        /// them.
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        fn contacts(&self) -> Vec<String> {
            self.pointer_events()
                .iter()
                .filter_map(contact_line)
                .collect()
        }
    }

    /// A touchpad hold and swipe the compositor sends through
    /// `zwp_pointer_gestures_v1` version 3 reach the window as one hold and
    /// one swipe, its steps summed into its travel where the cursor rests,
    /// and the window is told both reach it.
    fn a_touchpad_swipe_and_hold_reach_the_window_through_the_wire() {
        let session = Session::open(
            Offer::default().seat(7).pointer_gestures(3),
            WindowOptions::default().title("gestures"),
        );
        let client_activity = session.heard_until("a swipe and a hold object", |client_activity| {
            client_activity.swipes > 0 && client_activity.holds > 0
        });
        assert_eq!(
            client_activity.touches, 0,
            "a seat offered without a touchscreen hands the host no touch object"
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        for step in [
            Step::PointerEnter { x: 40.0, y: 30.0 },
            Step::HoldBegin { fingers: 2 },
            Step::HoldEnd { cancelled: true },
            Step::SwipeBegin { fingers: 3 },
            Step::SwipeUpdate { dx: -20.0, dy: 0.0 },
            Step::SwipeUpdate { dx: -10.0, dy: 4.0 },
            Step::SwipeEnd { cancelled: false },
        ] {
            session.compositor.play(step);
        }
        session.turn_until("the swipe's end", |session| {
            session.touchpad().last().map(String::as_str) == Some("swipe 3 End")
        });
        assert_eq!(
            session.touchpad(),
            [
                "hold Begin",
                "hold Cancelled",
                "swipe 3 Start",
                "swipe 3 travel (-20, 0)",
                "swipe 3 travel (-30, 4)",
                "swipe 3 End",
            ]
        );
        assert_eq!(
            session.touchpad_availability(),
            Some((Availability::Native, Availability::Native))
        );
    }

    /// A gestures global older than version 3 has no hold: the host binds no
    /// hold object, the window is told no hold reaches it, and a swipe still
    /// does.
    fn a_gestures_global_without_holds_gives_the_window_none() {
        let session = Session::open(
            Offer::default().seat(7).pointer_gestures(2),
            WindowOptions::default().title("no holds"),
        );
        let client_activity = session.heard_until("a swipe object", |client_activity| {
            client_activity.swipes > 0
        });
        assert_eq!(
            (client_activity.gestures, client_activity.holds),
            (Some(2), 0)
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        for step in [
            Step::PointerEnter { x: 40.0, y: 30.0 },
            Step::HoldBegin { fingers: 2 },
            Step::SwipeBegin { fingers: 4 },
            Step::SwipeEnd { cancelled: true },
        ] {
            session.compositor.play(step);
        }
        session.turn_until("the swipe's cancel", |session| {
            session.touchpad().last().map(String::as_str) == Some("swipe 4 Cancelled")
        });
        assert_eq!(session.touchpad(), ["swipe 4 Start", "swipe 4 Cancelled"]);
        assert_eq!(
            session.touchpad_availability(),
            Some((Availability::Unavailable, Availability::Native))
        );
    }

    /// Two touch points and a touchpad pinch, sent through the wire the way
    /// a compositor reports a touchscreen (`wl_touch`, a frame per report)
    /// and a touchpad (`zwp_pointer_gesture_pinch_v1`), are journalled as the
    /// host's registry heard them ([`hold_wire_recording`]).
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    fn touches_and_a_pinch_through_the_wire_are_recorded() {
        hold_wire_recording(
            WireRecording {
                name: "wayland_scripted_touch_and_pinch",
                golden: include_str!("native_recording/wayland_scripted_touch_and_pinch.jsonl"),
                offer: Offer::default().seat(7).touch().pointer_gestures(3),
                ready: |client_activity| client_activity.touches > 0 && client_activity.pinches > 0,
                last: "panzoom end",
                prelude: Vec::new(),
                settled: |_| true,
            },
            [
                Step::TouchDown {
                    id: 0,
                    x: 100.0,
                    y: 80.0,
                },
                Step::TouchDown {
                    id: 1,
                    x: 200.0,
                    y: 80.0,
                },
                Step::TouchMotion {
                    id: 1,
                    x: 210.0,
                    y: 90.0,
                },
                Step::TouchUp { id: 0 },
                Step::TouchUp { id: 1 },
                Step::TouchDown {
                    id: 2,
                    x: 50.0,
                    y: 50.0,
                },
                Step::TouchCancel,
                Step::PointerEnter { x: 40.0, y: 30.0 },
                Step::PinchBegin { fingers: 2 },
                Step::PinchUpdate {
                    dx: 4.0,
                    dy: -2.0,
                    scale: 1.5,
                    rotation: 10.0,
                },
                Step::PinchUpdate {
                    dx: 0.0,
                    dy: 0.0,
                    scale: 2.0,
                    rotation: 0.0,
                },
                Step::PinchEnd { cancelled: false },
            ],
        );
    }

    /// A pen told through `zwp_tablet_tool_v2` (a tool of type `pen` with
    /// pressure and tilt, each report closed by its frame) hovers in, moves
    /// tilted, presses, drags harder, lifts and leaves, after its tablet was
    /// unplugged and plugged back more times than a seat holds tablets, and is
    /// journalled as the host's registry heard it ([`hold_wire_recording`]).
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    fn a_pen_through_the_wire_is_recorded() {
        hold_wire_recording(
            WireRecording {
                name: "wayland_scripted_pen",
                golden: include_str!("native_recording/wayland_scripted_pen.jsonl"),
                offer: Offer::default().seat(7).tablet(),
                ready: |client_activity| client_activity.tablet_seats > 0,
                last: "leave Pen { tool: Tip }",
                // Past the tablets a seat holds: each replug lets the old
                // tablet go, so the pen still comes into proximity.
                prelude: vec![Step::TabletReplugged; 5],
                settled: |client_activity| client_activity.tablets_released >= 5,
            },
            [
                Step::PenIn { x: 60.0, y: 40.0 },
                Step::PenMotion {
                    x: 64.0,
                    y: 44.0,
                    pressure: 0.0,
                    tilt: (30.0, -15.0),
                },
                Step::PenDown { pressure: 0.25 },
                Step::PenMotion {
                    x: 80.0,
                    y: 50.0,
                    pressure: 0.75,
                    tilt: (30.0, -15.0),
                },
                Step::PenUp,
                Step::PenOut,
            ],
        );
    }

    /// A key the compositor reports through `wl_keyboard` (the keyboard
    /// entering, `A` pressed and released under the compositor's keymap) is
    /// journalled in the window's stream as the window heard it, and the
    /// journal matches the checked-in `wayland_scripted_keys` (a run with
    /// `FLUI_NATIVE_RECORDING_BLESS` writes it).
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    fn a_key_through_the_wire_is_recorded() {
        use flui_native::journal::codec::{Backend, NativeRecording, Row, Stream};
        use flui_native::journal::recorder::{Privacy, Recorder};
        use flui_platform::input::keyboard::KeyEvent;

        let recorder = Recorder::with_privacy(Backend::Wayland, Privacy::KeepText);
        let session = Session::open(
            Offer::default().seat(7),
            WindowOptions::default().title("wayland_scripted_keys"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        session.compositor.play(Step::KeyboardEnter);
        for down in [true, false] {
            session.compositor.play(Step::Key { code: KEY_A, down });
        }
        session.turn_until("the release", |session| {
            session.keys().contains(&KeyState::Up)
        });
        let delivered: Vec<KeyEvent> = session
            .handler
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::Keyboard(key)) => Some(key),
                _ => None,
            })
            .collect();
        drop(session);
        let windows: Vec<NativeRecording> = recorder
            .finish()
            .into_iter()
            .filter(|journal| journal.header.stream == Stream::Window)
            .collect();
        let [journal] = windows.as_slice() else {
            panic!("one window, one window stream: {}", windows.len());
        };
        let keys = |journal: &NativeRecording| -> Vec<KeyEvent> {
            journal
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Key { event, .. } => Some(event.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            keys(journal),
            delivered,
            "the window stream journals every key the window heard, in order"
        );
        let mut written = Vec::new();
        journal.write(&mut written).expect("a recording writes");
        if std::env::var_os("FLUI_NATIVE_RECORDING_BLESS").is_some() {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/native_recording/wayland_scripted_keys.jsonl"
            );
            std::fs::write(path, &written).expect("the recording is written");
        }
        // Each run stamps its keys and mints their presses anew: the golden holds no press, and is
        // compared without times.
        let timeless = |journal: &NativeRecording| -> Vec<KeyEvent> {
            keys(journal)
                .into_iter()
                .map(|key| {
                    let origin = flui_platform::EventTime::from_nanos(0);
                    KeyEvent::new(key.state, key.key, key.code, origin)
                        .with_location(key.location)
                        .with_modifiers(key.modifiers)
                        .with_composition(key.composition)
                })
                .collect()
        };
        let golden = NativeRecording::read(
            include_str!("native_recording/wayland_scripted_keys.jsonl").as_bytes(),
        )
        .expect("the checked-in recording reads");
        assert_eq!(
            timeless(&golden),
            timeless(journal),
            "the run matches the checked-in recording"
        );
    }

    /// What a recording through the wire is: the checked-in file, the offer,
    /// when the host is ready for the steps, the steps played before them and
    /// what the compositor hears once the host settled those, and the outline
    /// line the window hears last.
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    struct WireRecording {
        name: &'static str,
        golden: &'static str,
        offer: Offer,
        ready: fn(&ClientActivity) -> bool,
        last: &'static str,
        prelude: Vec<Step>,
        settled: fn(&ClientActivity) -> bool,
    }

    /// Play `steps` to a window of the host on a compositor offering
    /// `recording.offer`, journalling the registry the host makes: the
    /// recording replays to what the window was delivered, the written file
    /// reads back alike, and its outline ([`contact_line`]) matches the
    /// checked-in `recording.golden` (a run with
    /// `FLUI_NATIVE_RECORDING_BLESS` writes the file, which the next build
    /// compares with). A recording needs `native-capture` in a debug build.
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    fn hold_wire_recording(recording: WireRecording, steps: impl IntoIterator<Item = Step>) {
        use flui_native::journal::codec::NativeRecording;

        let recorder = flui_native::journal::recorder::Recorder::start(
            flui_native::journal::codec::Backend::Wayland,
        );
        let session = Session::open(
            recording.offer,
            WindowOptions::default().title(recording.name),
        );
        session.heard_until("the objects the steps reach", recording.ready);
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        for step in recording.prelude {
            session.compositor.play(step);
        }
        session.heard_until("the prelude settled", recording.settled);
        for step in steps {
            session.compositor.play(step);
        }
        session.turn_until(recording.last, |session| {
            session.contacts().last().map(String::as_str) == Some(recording.last)
        });
        let delivered = session.pointer_events();
        let lines = session.contacts();
        drop(session);
        let registries: Vec<NativeRecording> = recorder
            .finish()
            .into_iter()
            .filter(|journal| {
                journal.header.stream == flui_native::journal::codec::Stream::Registry
            })
            .collect();
        let [journal] = registries.as_slice() else {
            panic!("one registry, the seat's: {}", registries.len());
        };
        let replayed: Vec<PointerEvent> = journal
            .replay()
            .expect("a registry's recording replays")
            .into_iter()
            .filter_map(|input| match input {
                PlatformInput::Pointer(event) => Some(event),
                _ => None,
            })
            .collect();
        assert_eq!(
            replayed, delivered,
            "the journal replays to what the window was delivered"
        );
        let mut written = Vec::new();
        journal.write(&mut written).expect("a recording writes");
        if std::env::var_os("FLUI_NATIVE_RECORDING_BLESS").is_some() {
            let path = format!(
                "{}/tests/native_recording/{}.jsonl",
                env!("CARGO_MANIFEST_DIR"),
                recording.name
            );
            std::fs::write(path, &written).expect("the recording is written");
        }
        let outline = |journal: &NativeRecording| -> Vec<String> {
            journal
                .replay()
                .expect("a registry's recording replays")
                .iter()
                .filter_map(PlatformInput::as_pointer)
                .filter_map(contact_line)
                .collect()
        };
        assert_eq!(
            outline(journal),
            lines,
            "the outline is what the window heard"
        );
        let read_back =
            NativeRecording::read(written.as_slice()).expect("the written recording reads back");
        assert_eq!(
            outline(&read_back),
            lines,
            "the written recording replays alike"
        );
        let golden = NativeRecording::read(recording.golden.as_bytes())
            .expect("the checked-in recording reads");
        assert_eq!(
            outline(&golden),
            lines,
            "the run matches the checked-in recording"
        );
    }

    /// A contact's event without its time, which each run stamps anew: its
    /// kind, its pointer and where it is, or a pinch's phase and transform.
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    fn contact_line(event: &PointerEvent) -> Option<String> {
        use flui_platform::input::pointer::{PanZoomPhase, PointerSample};

        // A pen's pressure and tilt, which a touch point here has not.
        let sensors = |sample: &PointerSample| -> String {
            let pressure = sample
                .pressure
                .map_or_default(|pressure| format!(" pressure={:.3}", pressure.get()));
            let tilt = sample.orientation.map_or_default(|orientation| {
                format!(
                    " altitude={:.3} azimuth={:.3}",
                    orientation.altitude().unwrap_or(f64::NAN),
                    orientation.azimuth().unwrap_or(f64::NAN)
                )
            });
            format!("{pressure}{tilt}")
        };
        Some(match event {
            PointerEvent::Enter(signal) => format!("enter {:?}", signal.pointer.kind),
            PointerEvent::Leave(signal) => format!("leave {:?}", signal.pointer.kind),
            PointerEvent::Down(press) => {
                let at = press.sample.position.get();
                format!(
                    "down {:?} p{} ({}, {}){}",
                    press.pointer.kind,
                    press.pointer.id.get(),
                    at.x,
                    at.y,
                    sensors(&press.sample)
                )
            }
            PointerEvent::Move(movement) => {
                let sample = movement.current();
                let at = sample.position.get();
                format!(
                    "move {:?} p{} ({}, {}){}",
                    movement.pointer.kind,
                    movement.pointer.id.get(),
                    at.x,
                    at.y,
                    sensors(sample)
                )
            }
            PointerEvent::Up(release) => format!(
                "up {:?} p{}",
                release.pointer.kind,
                release.pointer.id.get()
            ),
            PointerEvent::Cancel(cancel) => format!(
                "cancel {:?} p{} {:?}",
                cancel.pointer.kind,
                cancel.pointer.id.get(),
                cancel.reason
            ),
            PointerEvent::PanZoom(gesture) => match gesture.phase {
                PanZoomPhase::Start => "panzoom start".to_owned(),
                PanZoomPhase::Update(transform) => format!("panzoom update {transform:?}"),
                PanZoomPhase::End => "panzoom end".to_owned(),
                _ => format!("panzoom {:?}", gesture.phase),
            },
            _ => return None,
        })
    }

    /// A held key repeats on a seat older than `repeat_info` (version 4),
    /// which never tells the repeat: at 25 a second after 600 ms.
    fn a_seat_too_old_to_tell_its_repeat_repeats_a_held_key() {
        let session = Session::open(
            Offer::default().seat(3),
            WindowOptions::default().title("an old seat"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        session.compositor.play(Step::KeyboardEnter);
        session.compositor.play(Step::Key {
            code: KEY_A,
            down: true,
        });
        session.turn_until("the press", |session| {
            session.keys().contains(&KeyState::Down(KeyPress::First))
        });
        let pressed = Instant::now();
        let repeats = |session: &Session| {
            session
                .keys()
                .iter()
                .filter(|key| **key == KeyState::Down(KeyPress::AutoRepeat))
                .count()
        };
        session.turn_until("the first repeat", |session| repeats(session) > 0);
        let first = pressed.elapsed();
        let held = Duration::from_millis(1_600);
        while pressed.elapsed() < held {
            run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
        }
        session.compositor.play(Step::Key {
            code: KEY_A,
            down: false,
        });
        session.turn_until("the release", |session| {
            session.keys().contains(&KeyState::Up)
        });
        assert!(
            first >= Duration::from_millis(550),
            "the first repeat came {first:?} after the press, before the 600 ms delay"
        );
        // 1 000 ms of repeats at 25 a second, give or take the turns.
        let count = repeats(&session);
        assert!(
            (18..=28).contains(&count),
            "{count} repeats in {held:?} held: not 25 a second after 600 ms"
        );
    }

    /// A window the compositor never draws (it answers no frame callback, as
    /// for a hidden surface) holds the loop for no frame: each turn returns
    /// in its time, and the window is asked for a frame again only once the
    /// callback's grace has run out.
    fn a_window_the_compositor_never_draws_keeps_the_loop_turning() {
        let session = Session::open(
            Offer::default().withhold_frame_callbacks(),
            WindowOptions::default().title("never drawn"),
        );
        let frames = |session: &Session| {
            session
                .handler
                .calls()
                .iter()
                .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
                .count()
        };
        let started = Instant::now();
        let span = Duration::from_millis(3_500);
        let mut drawn = 0;
        let mut longest = Duration::ZERO;
        while started.elapsed() < span {
            session.window.request_redraw();
            let turn = Instant::now();
            run_for(&session.platform, Duration::from_millis(10)).expect("the loop turns");
            longest = longest.max(turn.elapsed());
            if frames(&session) > drawn {
                drawn = frames(&session);
                session.draw();
            }
        }
        session.heard_until("callbacks held back", |client_activity| {
            client_activity.withheld > 0
        });
        assert!(
            longest < Duration::from_millis(500),
            "a turn of 10 ms took {longest:?}"
        );
        // The first frame, then one per second's grace.
        assert!(
            (2..=5).contains(&drawn),
            "{drawn} frames in {span:?} with every callback held back"
        );
        // Once the compositor draws the window, frames come at its pace.
        session.compositor.play(Step::WithholdFrameCallbacks(false));
        let before = frames(&session);
        let deadline = Instant::now() + Duration::from_secs(1);
        while frames(&session) < before + 10 {
            session.window.request_redraw();
            run_for(&session.platform, Duration::from_millis(10)).expect("the loop turns");
            session.draw();
            assert!(
                Instant::now() < deadline,
                "{} frames in a second once the compositor draws",
                frames(&session) - before
            );
        }
    }

    /// A wake deadline that moves on every answer, as the runtime's in-flight
    /// floor does while a raster thread holds a frame of the window, polls no
    /// window the compositor never draws: the loop asks the window for its
    /// frame, which waits for the frame callback's grace, so it wakes for
    /// the deadline only once that grace runs out, as it would with no
    /// deadline, and delivers it then.
    fn a_moving_wake_deadline_polls_no_window_the_compositor_never_draws() {
        use flui_native::testing::app::{AppCall, AppLog};

        let compositor = ScriptedCompositor::start(Offer::default().withhold_frame_callbacks())
            .expect("the compositor starts");
        let platform = {
            let _bound = Watchdog::arm("the host connecting to the compositor");
            WaylandPlatform::try_new_at(compositor.socket())
                .expect("the host connects to the compositor")
        };
        let log = AppLog::new();
        // A deadline 50 ms ahead of every answer: each one is new, so the
        // loop arms it whether or not a frame ran since the last.
        log.answer_deadline_with(|| Some(Instant::now() + Duration::from_millis(50)));
        let frames = Rc::new(std::cell::Cell::new(0_usize));
        let drawn = Rc::clone(&frames);
        log.bootstrap(move |owner| {
            let handler = RecordingWindowHandler::new();
            let shown: Rc<std::cell::RefCell<Option<Rc<dyn HostWindow>>>> = Rc::default();
            let target = Rc::clone(&shown);
            // Each frame is presented as a renderer presents it, which arms
            // the frame callback the compositor never answers.
            handler.react_to_frame(move |_| {
                if let Some(window) = target.borrow().as_ref() {
                    window
                        .surface_target()
                        .pre_present_notify(None, SwapChainStatistics::None);
                    let _ = present(window.as_ref());
                    drawn.set(drawn.get() + 1);
                }
            });
            let window = owner
                .open_window(
                    WindowOptions::default().title("polled by no deadline"),
                    Rc::clone(&handler) as _,
                )
                .expect("a window opens")
                .try_ready()
                .expect("at once");
            shown.replace(Some(window));
            let proxy = owner.proxy();
            std::thread::spawn(move || {
                hold_for(Duration::from_millis(3_000));
                let _ = proxy.request_quit();
            });
            Ok(())
        });
        Box::new(platform)
            .run(Rc::clone(&log) as _)
            .expect("the run ends");
        let asked = log.count(AppCall::WakeDeadline);
        // The first frame, then one at the first callback's grace: the
        // deadline is delivered at the grace, not lost.
        assert!(
            frames.get() >= 2,
            "{} frames in three seconds: the deadline was not delivered at the grace",
            frames.get()
        );
        // Polled at the deadline's pace, the loop would turn about sixty
        // times in three seconds; at the graces it turns a few times.
        assert!(
            asked < 20,
            "the loop turned {asked} times in three seconds for a window whose frame \
             callback is withheld"
        );
    }

    /// An animated window on a screen of 25 Hz, whose compositor takes what a
    /// refresh shows 10 ms before it: each frame takes 5 ms and is taken, so
    /// it starts some 20 ms before the refresh that shows it, not at the frame
    /// callback of the commit before, 50 ms before it. None is lost to that:
    /// each refresh shows the next one, whose animations moved on by one. A
    /// frame asked for after a rest starts at once.
    fn a_frame_starts_as_late_as_the_compositor_takes_it() {
        const EVERY: Duration = Duration::from_millis(40);
        const TAKES_BEFORE: Duration = Duration::from_millis(10);
        const WORK: Duration = Duration::from_millis(5);
        /// The first frames start as if they took most of a refresh, until some 45 took less;
        /// and a busy machine makes some take that long, which the window allows for. So the
        /// last frames are looked at again and again, until they are as they are on a quiet one.
        const LEARNS: usize = 60;
        const LAST: usize = 20;
        const MOST: usize = 240;

        let session = Session::open(
            Offer::default().refreshes(Refreshes::new(EVERY, TAKES_BEFORE)),
            WindowOptions::default().title("late"),
        );
        let animates = Rc::new(Cell::new(true));
        let starts: Rc<RefCell<Vec<(Instant, FrameRequest)>>> = Rc::default();
        session.handler.react_to_frame({
            let window = Rc::downgrade(&session.window);
            let (animates, starts) = (Rc::clone(&animates), Rc::clone(&starts));
            move |request| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                starts.borrow_mut().push((Instant::now(), request));
                hold_for(WORK);
                let epoch = u64::try_from(starts.borrow().len()).expect("a few frames");
                window
                    .surface_target()
                    .pre_present_notify(Some(frame(epoch)), SwapChainStatistics::None);
                assert!(present(window.as_ref()), "the frame has a buffer");
                if animates.get() {
                    window.request_redraw();
                }
            }
        });
        session.window.request_redraw();
        // Each shows the frame after the last, whose animations moved on by a refresh, and
        // which was told the refresh it is seen at.
        let near = |one: Duration, other: Duration| one.abs_diff(other) < Duration::from_millis(1);
        let in_step = |two: &[(Instant, (Instant, FrameRequest))]| {
            let [(before, (_, last)), (at, (_, request))] = two else {
                return false;
            };
            let moved = request.vsync.saturating_duration_since(last.vsync);
            let due = (request.target_present).map(|due| Duration::from_nanos(due.as_nanos()));
            *at - *before == EVERY
                && near(moved, EVERY)
                && due.is_some_and(|due| near(due, *at - event_epoch()))
        };
        for frames in (LEARNS..=MOST).step_by(LAST) {
            let client_activity = session.heard_until("frames shown", |client_activity| {
                client_activity.displayed_buffers.len() >= frames
            });
            let seen: Vec<(Instant, (Instant, FrameRequest))> = client_activity.displayed_buffers
                [frames - LAST..frames]
                .iter()
                .map(|shown| (shown.at, starts.borrow()[shown.frame as usize - 1]))
                .collect();
            let mut ages: Vec<Duration> = seen.iter().map(|(at, start)| *at - start.0).collect();
            ages.sort_unstable();
            let in_step = seen.windows(2).filter(|two| in_step(two)).count();
            if ages[LAST / 2] < EVERY && in_step * 4 >= (LAST - 1) * 3 {
                break;
            }
            assert!(
                frames < MOST,
                "{in_step} of {LAST} frames were in step with a screen of {EVERY:?} for each \
                 refresh, and they started so long before they were seen: {ages:?}"
            );
        }

        animates.set(false);
        run_for(&session.platform, EVERY * 8).expect("the loop turns");
        let drawn = starts.borrow().len();
        let asked = Instant::now();
        session.window.request_redraw();
        session.heard_until("the frame after the rest", |_| {
            starts.borrow().len() > drawn
        });
        let waited = starts.borrow()[drawn].0 - asked;
        assert!(
            waited < EVERY / 2,
            "the frame after a rest waited {waited:?}"
        );
    }

    /// The stamp of a window's `epoch`th frame.
    fn frame(epoch: u64) -> FrameStamp {
        FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            FrameEpoch::from_raw(epoch),
            SurfaceGeneration::ZERO.next(),
        )
    }

    /// A window the compositor never configures opens and holds nothing: the
    /// open returns, each turn returns in its time, and the window is asked
    /// for no frame, which it could not draw; the configure that comes late
    /// gets it its first frame.
    fn a_window_the_compositor_never_configures_holds_nothing() {
        let started = Instant::now();
        let session = Session::open(
            Offer::default().first_configure(None),
            WindowOptions::default().title("never configured"),
        );
        let frames = |session: &Session| {
            session
                .handler
                .calls()
                .iter()
                .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
                .count()
        };
        for _ in 0..50 {
            session.window.request_redraw();
            let turn = Instant::now();
            run_for(&session.platform, Duration::from_millis(10)).expect("the loop turns");
            assert!(
                turn.elapsed() < Duration::from_millis(500),
                "a turn took {:?}",
                turn.elapsed()
            );
        }
        assert!(
            started.elapsed() < PATIENCE,
            "the open waited for a configure"
        );
        assert_eq!(
            frames(&session),
            0,
            "a frame was asked of an unconfigured window"
        );
        assert_eq!(
            session.compositor.client_activity().frames,
            0,
            "nothing was committed"
        );
        session.compositor.play(Step::Configure(
            Configure::default().state(ToplevelState::Activated),
        ));
        session.turn_until("the first frame after the late configure", |session| {
            frames(session) > 0 && session.compositor.client_activity().frames > 0
        });
    }

    /// A fractional scale no screen has (zero, or past `DevicePixelRatio`'s
    /// range) is refused and leaves the window at the scale it had; one a
    /// screen can have but past the largest a buffer is drawn at draws at
    /// that largest.
    fn a_fractional_scale_no_screen_has_leaves_the_window_at_its_scale() {
        let session = Session::open(
            Offer::default().fractional_scale(),
            WindowOptions::default().title("fractional"),
        );
        let told = |numerator: u32, expected: f64, what: &str| {
            session
                .compositor
                .play(Step::PreferFractionalScale(numerator));
            session.turn_until(what, |session| session.scale() == Some(expected));
            // A refusal changes nothing: give it turns to show if it did.
            for _ in 0..20 {
                run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
            }
            assert_eq!(session.scale(), Some(expected), "{what}");
        };
        told(180, 1.5, "the window at 1.5");
        told(0, 1.5, "a zero scale refused");
        told(
            120 * 20,
            MAX_BUFFER_SCALE,
            "twenty drawn at the largest buffer scale",
        );
        told(120 * 1_000, MAX_BUFFER_SCALE, "a thousand refused");
    }

    /// An output the compositor removes while the window's surface is on it,
    /// with no `leave`, no longer sets the window's scale or holds it: the
    /// window takes the scale of the output it is still on.
    fn an_output_removed_under_a_window_leaves_it_on_the_others() {
        let offer = Offer::default().compositor(5).outputs([
            OutputOffer::new(1920, 1080, 1),
            OutputOffer::new(2560, 1440, 2),
        ]);
        let session = Session::open(offer, WindowOptions::default().title("two outputs"));
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        session.compositor.play(Step::Enter(0));
        session.compositor.play(Step::Enter(1));
        session.turn_until("the window at scale 2, on both outputs", |session| {
            session.scale() == Some(2.0)
                && compositor_report(session.window.as_ref())
                    .is_some_and(|report| report.outputs.len() == 2)
        });
        session.compositor.play(Step::RemoveOutput(1));
        session.turn_until("the window back at scale 1", |session| {
            session.scale() == Some(1.0)
        });
        let report = compositor_report(session.window.as_ref()).expect("a Wayland window");
        assert!(
            !session.window.state().occluded,
            "the window is still on an output; it reported {report:?}"
        );
    }

    /// Two outputs of different scales are each measured in their own
    /// logical pixels: an output's extent is its mode over its own scale, its
    /// whole area usable (Wayland reports no work area), its origin the
    /// compositor's arrangement. Wayland tells no window where it is, so the
    /// window publishes no position on either output, nor once the one under
    /// it goes.
    fn two_outputs_of_different_scales_are_each_their_own_logical_pixels() {
        use flui_foundation::geometry::{Rect, Size};

        let offer = Offer::default().compositor(5).outputs([
            OutputOffer::new(1920, 1080, 1),
            OutputOffer::new(2560, 1440, 2),
        ]);
        let session = Session::open(offer, WindowOptions::default().title("two scales"));
        let displays = |session: &Session| {
            session
                .platform
                .display_snapshot()
                .map_or_else(|_| Vec::new(), |snapshot| snapshot.displays().to_vec())
        };
        session.turn_until("both outputs in the snapshot", |session| {
            displays(session).len() == 2
        });
        let mut extents: Vec<(Size<f64>, f64, Rect<f64>)> = displays(&session)
            .iter()
            .map(|display| {
                (
                    display.bounds.extent(),
                    display.scale_factor.get(),
                    display.bounds.usable(),
                )
            })
            .collect();
        extents.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(
            extents,
            [
                (
                    Size::new(1920.0, 1080.0),
                    1.0,
                    Rect::from_ltrb(0.0, 0.0, 1920.0, 1080.0)
                ),
                (
                    Size::new(1280.0, 720.0),
                    2.0,
                    Rect::from_ltrb(0.0, 0.0, 1280.0, 720.0)
                ),
            ],
            "each output in its own logical pixels, all of it usable"
        );
        session.compositor.play(Step::Enter(0));
        session.compositor.play(Step::Enter(1));
        session.turn_until("the window on both outputs", |session| {
            compositor_report(session.window.as_ref())
                .is_some_and(|report| report.outputs.len() == 2)
        });
        assert_eq!(
            session.window.state().outer.position(),
            None,
            "a Wayland window publishes no position"
        );

        // The output under the window goes: the window is on the other, and
        // still publishes no position.
        session.compositor.play(Step::RemoveOutput(1));
        session.turn_until("the window back at scale 1", |session| {
            session.scale() == Some(1.0)
        });
        assert_eq!(session.window.state().outer.position(), None);
    }

    /// A `SetMode` out of fullscreen the compositor answers in two configures
    /// changes the published mode once, from fullscreen to the mode asked:
    /// the configure between, normal on the way to maximized or the
    /// maximized mode a compositor restores on the way to normal, is
    /// acknowledged and drawn at its size, and no snapshot names its mode.
    /// Back in normal mode the window has the size it had before. A newer
    /// request replaces the wait of an older one the compositor is still
    /// answering, also one for the mode the window is in. A `SetSize` out of
    /// fullscreen asks for normal mode as `SetMode` does: the maximized mode
    /// a compositor restores on the way is not published, nor is the one a
    /// `SetMode` before it in the same turn asked for, and the window ends
    /// normal at the size asked.
    fn a_mode_the_compositor_reaches_in_two_configures_is_published_once() {
        use flui_platform::{WindowCommand, WindowExtent, WindowMode};
        let normal = || Configure::default().state(ToplevelState::Activated);
        let maximized = || normal().size(1920, 1040).state(ToplevelState::Maximized);
        let fullscreen = || normal().size(1920, 1080).state(ToplevelState::Fullscreen);
        let mode = WindowCommand::SetMode;
        let sized = WindowExtent::try_new(Size::new(500.0, 400.0)).expect("an extent");
        // (the configures that take the window to fullscreen, the commands
        // out of it with no turn between, the configures that answer, the mode
        // between, the mode the window ends in)
        let table: [(&[_], &[_], [_; 2], _, _); 5] = [
            (
                &[fullscreen()],
                &[mode(WindowMode::Maximized)],
                [normal(), maximized()],
                WindowMode::Normal,
                WindowMode::Maximized,
            ),
            (
                &[maximized(), fullscreen()],
                &[mode(WindowMode::Normal)],
                [maximized(), normal()],
                WindowMode::Maximized,
                WindowMode::Normal,
            ),
            (
                &[fullscreen()],
                &[mode(WindowMode::Maximized), mode(WindowMode::Fullscreen)],
                [maximized(), fullscreen()],
                WindowMode::Maximized,
                WindowMode::Fullscreen,
            ),
            (
                &[fullscreen()],
                &[mode(WindowMode::Maximized), WindowCommand::SetSize(sized)],
                [maximized(), normal()],
                WindowMode::Maximized,
                WindowMode::Normal,
            ),
            (
                &[maximized(), fullscreen()],
                &[WindowCommand::SetSize(sized)],
                [maximized(), normal()],
                WindowMode::Maximized,
                WindowMode::Normal,
            ),
        ];
        for (into, commands, answers, between, asked) in table {
            let session = Session::open(Offer::default(), WindowOptions::default().title("modes"));
            session.turn_until("the window's first frame", |session| {
                session.compositor.client_activity().frames > 0
            });
            let opened = session.window.state().content_size;
            for configure in into {
                session.configure(configure.clone());
            }
            assert_eq!(session.window.state().mode, WindowMode::Fullscreen);
            let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
            let log = Rc::clone(&seen);
            let window = Rc::downgrade(&session.window);
            session.handler.react_to_state_change(move || {
                if let Some(window) = window.upgrade() {
                    log.borrow_mut().push(window.state().mode);
                }
            });
            for command in commands {
                session
                    .window
                    .admit_and_apply(command.clone())
                    .expect("the compositor takes every mode and size");
            }
            for configure in answers {
                session.configure(configure);
            }
            let state = session.window.state();
            let seen = seen.borrow().clone();
            assert!(
                !seen.contains(&between),
                "{commands:?} read {between:?} on the way: {seen:?}"
            );
            assert_eq!(state.mode, asked, "{commands:?}: {seen:?}");
            if asked == WindowMode::Normal {
                let size = if commands.contains(&WindowCommand::SetSize(sized)) {
                    sized
                } else {
                    opened
                };
                assert_eq!(state.content_size, size, "{commands:?}");
            }
        }
    }

    /// A mode change the compositor does not carry out is published once the
    /// window stops waiting for it, with nothing from the compositor to wake
    /// the loop then: one blocking stretch of the loop, longer than the
    /// wait, ends with the mode the compositor configured.
    fn a_mode_the_compositor_does_not_carry_out_is_published_when_the_wait_ends() {
        use flui_platform::{WindowCommand, WindowMode};
        let session = Session::open(Offer::default(), WindowOptions::default().title("refused"));
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let normal = Configure::default().state(ToplevelState::Activated);
        session.configure(
            normal
                .clone()
                .size(1920, 1080)
                .state(ToplevelState::Fullscreen),
        );
        session
            .window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Maximized))
            .expect("the compositor takes every mode");
        // Out of fullscreen, but never maximized.
        session.configure(normal);
        assert_eq!(session.window.state().mode, WindowMode::Fullscreen);
        run_for(&session.platform, Duration::from_millis(2_500)).expect("the loop turns");
        assert_eq!(session.window.state().mode, WindowMode::Normal);
    }

    /// A burst of configures, each of another size, sent before the loop
    /// turns, settles on the last: the window acknowledges only the newest
    /// configure it has read each time it carries them out, so the 200 cost
    /// a few acknowledgements (one per read of the socket, at most four
    /// here), in order, the last of them the burst's last, whose size the
    /// window takes.
    fn a_configure_storm_settles_on_the_last_configure() {
        const STORM: usize = 200;
        let session = Session::open(Offer::default(), WindowOptions::default().title("a storm"));
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let before = session.compositor.client_activity();
        let storm = i32::try_from(STORM).expect("a small storm");
        for step in 1..=storm {
            session.compositor.play(Step::Configure(
                Configure::default()
                    .size(400 + step, 300 + step)
                    .state(ToplevelState::Activated),
            ));
        }
        // The whole burst is on its way before the loop turns again.
        eventually("the compositor sends the storm", PATIENCE, || {
            (session.compositor.client_activity().configures.len()
                >= before.configures.len() + STORM)
                .then_some(())
        });
        let last = Size::new(f64::from(400 + storm), f64::from(300 + storm));
        session.turn_until("the last configure's size", |session| {
            session.window.state().content_size.get() == last
        });
        let sent = session.compositor.client_activity().configures;
        let last_serial = *sent.last().expect("configures were sent");
        let client_activity = session
            .heard_until("the last configure acknowledged", |client_activity| {
                client_activity.acknowledged.last() == Some(&last_serial)
            });
        let storm_acks = &client_activity.acknowledged[before.acknowledged.len()..];
        assert!(
            storm_acks.is_sorted() && storm_acks.iter().all(|serial| sent.contains(serial)),
            "serials acknowledged in order, each one sent: {storm_acks:?}"
        );
        assert!(
            storm_acks.len() <= 4,
            "{} acknowledgements of a burst of {STORM}: {storm_acks:?}",
            storm_acks.len()
        );
    }

    /// A window that draws takes each configure up with the frame it lays
    /// out at the configured size: the acknowledgement takes effect with a
    /// commit that attaches that frame's buffer, never with a commit of its
    /// own over the buffer drawn before it, which the viewport would stretch.
    fn a_configure_takes_effect_with_the_frame_drawn_at_its_size() {
        let session = Session::open(Offer::default(), WindowOptions::default().title("a resize"));
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let before = session
            .compositor
            .client_activity()
            .configures_without_frame;
        for step in 1..=5 {
            let size = (400 + 10 * step, 300 + 10 * step);
            session.configure(
                Configure::default()
                    .size(size.0, size.1)
                    .state(ToplevelState::Activated),
            );
            session.turn_until("the frame at the configured size", |session| {
                session.compositor.client_activity().buffer == Some(size)
            });
        }
        let client_activity = session.compositor.client_activity();
        assert_eq!(
            client_activity.configures_without_frame, before,
            "every configure took effect with its frame: {client_activity:?}"
        );
    }

    /// A configure whose frame never comes still takes effect: the window
    /// that asked for the frame and presents nothing commits it without one
    /// once its grace is over, and the compositor's resize goes on.
    fn a_configure_no_frame_takes_up_is_committed_without_one() {
        let session = Session::open(Offer::default(), WindowOptions::default().title("no frame"));
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let before = session.compositor.client_activity();
        let played = Instant::now();
        session.compositor.play(Step::Configure(
            Configure::default()
                .size(500, 400)
                .state(ToplevelState::Activated),
        ));
        let client_activity = session.heard_until(
            "the configure committed without a frame",
            |client_activity| {
                client_activity.configures_without_frame > before.configures_without_frame
            },
        );
        // The window waits `frame::CONFIGURE_COMMIT_GRACE` for a frame first.
        assert!(
            played.elapsed() >= Duration::from_millis(100),
            "committed without a frame before its grace: {:?}",
            played.elapsed()
        );
        assert_eq!(
            client_activity.acknowledged.last(),
            client_activity.configures.last(),
            "the configure is acknowledged"
        );
    }

    /// A configure waits for the frame on its way, whose present would commit
    /// it with a buffer of the old size: it is acknowledged once that frame
    /// has presented, for the next one, whose present commits it.
    fn a_configure_waits_for_the_frame_on_its_way() {
        // Without a viewport only a frame commits it, however late.
        let session = Session::open(
            Offer::default().viewporter(false),
            WindowOptions::default().title("a frame on its way"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let before = session
            .compositor
            .client_activity()
            .configures_without_frame;
        // A renderer that has not presented yet.
        let window = Rc::downgrade(&session.window);
        let started = Rc::new(Cell::new(0_u64));
        session.handler.react_to_frame({
            let started = Rc::clone(&started);
            move |_| {
                started.set(started.get() + 1);
                if let Some(window) = window.upgrade() {
                    (window.surface_target()).frame_sent_notify(frame(started.get()));
                }
            }
        });
        session.window.request_redraw();
        session.heard_until("the frame started", |_| started.get() == 1);
        // The resize asks for the next frame, then its configure comes.
        session.window.request_redraw();
        let sent = session.compositor.client_activity().configures.len();
        session.compositor.play(Step::Configure(
            Configure::default()
                .size(520, 380)
                .state(ToplevelState::Activated),
        ));
        let client_activity = session.heard_until("the configure sent", |client_activity| {
            client_activity.configures.len() > sent
        });
        let serial = client_activity.configures[sent];
        run_for(&session.platform, Duration::from_millis(150)).expect("the loop turns");
        let client_activity = session.compositor.client_activity();
        assert!(
            !client_activity.acknowledged.contains(&serial) && started.get() == 1,
            "the frame on its way would commit it at the old size: {client_activity:?}"
        );
        let presents = |epoch| {
            (session.window.surface_target())
                .pre_present_notify(Some(frame(epoch)), SwapChainStatistics::None);
            assert!(present(session.window.as_ref()), "the frame has a buffer");
        };
        presents(1);
        session.heard_until("the configure acknowledged", |client_activity| {
            client_activity.acknowledged.contains(&serial)
        });
        assert_eq!(started.get(), 2, "for the frame drawn at its size");
        presents(2);
        let client_activity = session
            .heard_until("the frame at the configured size", |client_activity| {
                client_activity.buffer == Some((520, 380))
            });
        assert_eq!(
            client_activity.configures_without_frame, before,
            "the configure took effect with its frame: {client_activity:?}"
        );
    }

    /// A frame that presents nothing holds back no configure that follows it:
    /// once the app runner says no frame is on its way to a present
    /// (`SurfaceTarget::frames_settled_notify`), the frame drawn at the
    /// configure's size starts at once and its present commits the configure,
    /// where the window would otherwise wait out the empty frame's grace.
    fn a_frame_that_presents_nothing_holds_no_configure_back() {
        let session = Session::open(
            Offer::default(),
            WindowOptions::default().title("empty frame"),
        );
        session.turn_until("the window's first frame", |session| {
            session.compositor.client_activity().frames > 0
        });
        let before = session
            .compositor
            .client_activity()
            .configures_without_frame;
        let frames = |session: &Session| {
            session
                .handler
                .calls()
                .iter()
                .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
                .count()
        };
        // Every frame from here settles without a present, as the runner
        // reports a frame with no work; the test presents by hand.
        let window = Rc::downgrade(&session.window);
        session.handler.react_to_frame(move |_| {
            if let Some(window) = window.upgrade() {
                let target = window.surface_target();
                target.frame_sent_notify(frame(1));
                target.frames_settled_notify(SettledFrames::Undrawn(frame(1)));
            }
        });
        let delivered = frames(&session);
        let empty_at = Instant::now();
        session.window.request_redraw();
        while frames(&session) == delivered {
            assert!(empty_at.elapsed() < PATIENCE, "the empty frame never came");
            run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
        }
        // The resize asks for the next frame, then its configure comes.
        session.window.request_redraw();
        let sent = session.compositor.client_activity().configures.len();
        session.compositor.play(Step::Configure(
            Configure::default()
                .size(520, 380)
                .state(ToplevelState::Activated),
        ));
        let client_activity = session.heard_until("the configure sent", |client_activity| {
            client_activity.configures.len() > sent
        });
        let serial = client_activity.configures[sent];
        while !session
            .compositor
            .client_activity()
            .acknowledged
            .contains(&serial)
        {
            assert!(
                empty_at.elapsed() < PATIENCE,
                "the configure was never acknowledged"
            );
            run_for(&session.platform, Duration::from_millis(5)).expect("the loop turns");
        }
        // It is not given up at a grace, nor committed without a frame at its own.
        assert!(
            empty_at.elapsed() < Duration::from_millis(100),
            "the empty frame held the configure back for {:?}",
            empty_at.elapsed()
        );
        session.draw();
        let client_activity = session
            .heard_until("the frame at the configured size", |client_activity| {
                client_activity.buffer == Some((520, 380))
            });
        assert_eq!(
            client_activity.configures_without_frame, before,
            "the configure took effect with its frame: {client_activity:?}"
        );
    }
    /// A compositor that closes the connection when the host asks for its
    /// window's toplevel, answering nothing, fails the open with an error,
    /// and the loop reports the lost connection: nothing waits on it.
    fn a_compositor_that_hangs_up_while_a_window_opens_fails_the_open() {
        let compositor = ScriptedCompositor::start(Offer::default().hang_up(HangUp::OnToplevel))
            .expect("the compositor starts");
        let platform = WaylandPlatform::try_new_at(compositor.socket())
            .expect("the host connects to the compositor");
        let started = Instant::now();
        let opened = platform.open_window(
            WindowOptions::default().title("hung up on"),
            RecordingWindowHandler::new() as _,
        );
        assert!(opened.is_err(), "the open failed");
        assert!(
            run_for(&platform, Duration::from_millis(10)).is_err(),
            "the loop reports the lost connection"
        );
        assert!(
            started.elapsed() < PATIENCE,
            "nothing waited on the dead peer"
        );
    }

    /// A compositor that closes the connection on the window's first frame
    /// ends the loop with an error, whatever the window still waits for.
    fn a_compositor_that_hangs_up_on_a_frame_ends_the_loop_with_an_error() {
        let session = Session::open(
            Offer::default().hang_up(HangUp::OnFirstFrame),
            WindowOptions::default().title("hung up on at the frame"),
        );
        session.draw();
        let deadline = Instant::now() + PATIENCE;
        loop {
            if run_for(&session.platform, Duration::from_millis(10)).is_err() {
                break;
            }
            assert!(Instant::now() < deadline, "the loop never saw the hang-up");
        }
        session.heard_until("every connection closed", |client_activity| {
            client_activity.clients == 0
        });
    }

    /// Each rule the compositor enforces ends the connection of a client that
    /// breaks it with that rule's protocol error: what makes a host that
    /// passes the cases above one that keeps the rules.
    fn the_compositor_refuses_each_request_a_strict_compositor_refuses() {
        use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_wm_base};
        use wrong_client::Wrong;

        let xdg_surface = |error: xdg_surface::Error| ("xdg_surface", error as u32);
        for (wrong, expected) in [
            (
                Wrong::BufferBeforeAcknowledgement,
                xdg_surface(xdg_surface::Error::UnconfiguredBuffer),
            ),
            (
                Wrong::SerialNeverSent,
                xdg_surface(xdg_surface::Error::InvalidSerial),
            ),
            (
                Wrong::SerialOlderThanAcknowledged,
                xdg_surface(xdg_surface::Error::InvalidSerial),
            ),
            (
                Wrong::BufferScaleBelowOne,
                (
                    "wl_surface",
                    wayland_client::protocol::wl_surface::Error::InvalidScale as u32,
                ),
            ),
            (
                Wrong::CursorOnToplevel,
                (
                    "wl_pointer",
                    wayland_client::protocol::wl_pointer::Error::Role as u32,
                ),
            ),
            (
                Wrong::BufferItsScaleDoesNotDivide,
                (
                    "wl_surface",
                    wayland_client::protocol::wl_surface::Error::InvalidSize as u32,
                ),
            ),
            (
                Wrong::RoleOnABuffer,
                (
                    "xdg_wm_base",
                    xdg_wm_base::Error::InvalidSurfaceState as u32,
                ),
            ),
        ] {
            let compositor =
                ScriptedCompositor::start(Offer::default().seat(7)).expect("the compositor starts");
            let refused = wrong_client::play(&compositor, wrong);
            assert!(
                refused,
                "{wrong:?}: the client's connection outlived its request"
            );
            eventually(
                &format!("{wrong:?}: {expected:?} is posted"),
                PATIENCE,
                || {
                    let errors = compositor.client_activity().errors;
                    if errors
                        .iter()
                        .any(|error| (error.interface, error.code) == expected)
                    {
                        return Some(());
                    }
                    None
                },
            );
        }
    }

    /// A Wayland client written to break one rule of the protocol, on
    /// `wayland-client` alone.
    mod wrong_client {
        use std::os::fd::AsFd as _;
        use std::os::unix::net::UnixStream;
        use std::time::Instant;

        use flui_native::testing::wayland_compositor::{ScriptedCompositor, Step};
        use wayland_client::protocol::wl_buffer::WlBuffer;
        use wayland_client::protocol::wl_compositor::WlCompositor;
        use wayland_client::protocol::wl_pointer::WlPointer;
        use wayland_client::protocol::wl_registry::{self, WlRegistry};
        use wayland_client::protocol::wl_seat::WlSeat;
        use wayland_client::protocol::wl_shm::{self, WlShm};
        use wayland_client::protocol::wl_shm_pool::WlShmPool;
        use wayland_client::protocol::wl_surface::WlSurface;
        use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
        use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
        use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
        use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};

        use super::{Configure, PATIENCE};

        /// The rule a client breaks.
        #[derive(Debug, Clone, Copy)]
        pub(super) enum Wrong {
            /// Commits its toplevel's buffer before it acknowledges a configure.
            BufferBeforeAcknowledgement,
            /// Acknowledges a serial the compositor never sent.
            SerialNeverSent,
            /// Acknowledges a serial older than one it acknowledged.
            SerialOlderThanAcknowledged,
            /// Sets a buffer scale of zero.
            BufferScaleBelowOne,
            /// Sets its toplevel's surface as its cursor.
            CursorOnToplevel,
            /// Commits a 63-pixel buffer at buffer scale 2.
            BufferItsScaleDoesNotDivide,
            /// Makes a surface that holds a buffer an `xdg_surface`.
            RoleOnABuffer,
        }

        /// The globals the client bound as they were announced, and the
        /// serials it was configured with.
        #[derive(Default)]
        struct BoundGlobals {
            compositor: Option<WlCompositor>,
            base: Option<XdgWmBase>,
            shm: Option<WlShm>,
            seat: Option<WlSeat>,
            serials: Vec<u32>,
        }

        impl Dispatch<WlRegistry, ()> for BoundGlobals {
            fn event(
                heard: &mut Self,
                registry: &WlRegistry,
                event: wl_registry::Event,
                (): &(),
                _: &Connection,
                queue: &QueueHandle<Self>,
            ) {
                let wl_registry::Event::Global {
                    name,
                    interface,
                    version,
                } = event
                else {
                    return;
                };
                match interface.as_str() {
                    "wl_compositor" => {
                        heard.compositor = Some(registry.bind(name, version.min(6), queue, ()));
                    }
                    "xdg_wm_base" => {
                        heard.base = Some(registry.bind(name, version.min(6), queue, ()));
                    }
                    "wl_shm" => heard.shm = Some(registry.bind(name, 1, queue, ())),
                    "wl_seat" => heard.seat = Some(registry.bind(name, version.min(7), queue, ())),
                    _ => {}
                }
            }
        }

        impl Dispatch<XdgSurface, ()> for BoundGlobals {
            fn event(
                heard: &mut Self,
                _: &XdgSurface,
                event: xdg_surface::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_surface::Event::Configure { serial } = event {
                    heard.serials.push(serial);
                }
            }
        }

        impl Dispatch<XdgWmBase, ()> for BoundGlobals {
            fn event(
                _: &mut Self,
                base: &XdgWmBase,
                event: xdg_wm_base::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_wm_base::Event::Ping { serial } = event {
                    base.pong(serial);
                }
            }
        }

        delegate_noop!(BoundGlobals: ignore WlCompositor);
        delegate_noop!(BoundGlobals: ignore WlSurface);
        delegate_noop!(BoundGlobals: ignore WlShm);
        delegate_noop!(BoundGlobals: ignore WlShmPool);
        delegate_noop!(BoundGlobals: ignore WlBuffer);
        delegate_noop!(BoundGlobals: ignore WlSeat);
        delegate_noop!(BoundGlobals: ignore WlPointer);
        delegate_noop!(BoundGlobals: ignore XdgToplevel);

        /// Open a toplevel on `compositor`, break `wrong`'s rule, and say
        /// whether the compositor ended the connection for it.
        pub(super) fn play(compositor: &ScriptedCompositor, wrong: Wrong) -> bool {
            let stream = UnixStream::connect(compositor.socket()).expect("the socket answers");
            let connection = Connection::from_socket(stream).expect("a connection");
            let mut queue = connection.new_event_queue::<BoundGlobals>();
            let handle = queue.handle();
            let mut bound_globals = BoundGlobals::default();
            let _registry = connection.display().get_registry(&handle, ());
            queue
                .roundtrip(&mut bound_globals)
                .expect("the registry answers");
            let wl_compositor = bound_globals
                .compositor
                .clone()
                .expect("wl_compositor is offered");
            let base = bound_globals.base.clone().expect("xdg_wm_base is offered");
            let shm = bound_globals.shm.clone().expect("wl_shm is offered");
            let seat = bound_globals.seat.clone().expect("a seat is offered");
            let surface = wl_compositor.create_surface(&handle, ());
            let xdg = base.get_xdg_surface(&surface, &handle, ());
            let _toplevel = xdg.get_toplevel(&handle, ());
            surface.commit();
            queue
                .roundtrip(&mut bound_globals)
                .expect("the first configure");
            let first = *bound_globals
                .serials
                .first()
                .expect("the compositor configured the toplevel");
            let buffer = |side: i32| {
                let file = tempfile::tempfile().expect("a buffer's memory");
                let bytes = side * side * 4;
                file.set_len(u64::try_from(bytes).expect("a small buffer"))
                    .expect("the memory is sized");
                let pool = shm.create_pool(file.as_fd(), bytes, &handle, ());
                pool.create_buffer(
                    0,
                    side,
                    side,
                    side * 4,
                    wl_shm::Format::Argb8888,
                    &handle,
                    (),
                )
            };
            match wrong {
                Wrong::BufferBeforeAcknowledgement => {
                    surface.attach(Some(&buffer(64)), 0, 0);
                    surface.commit();
                }
                Wrong::SerialNeverSent => xdg.ack_configure(first + 1_000),
                Wrong::SerialOlderThanAcknowledged => {
                    compositor.play(Step::Configure(Configure::default()));
                    let deadline = Instant::now() + PATIENCE;
                    while bound_globals.serials.len() < 2 {
                        assert!(Instant::now() < deadline, "no second configure came");
                        queue
                            .roundtrip(&mut bound_globals)
                            .expect("the second configure");
                    }
                    xdg.ack_configure(bound_globals.serials[1]);
                    xdg.ack_configure(first);
                }
                Wrong::BufferScaleBelowOne => surface.set_buffer_scale(0),
                Wrong::CursorOnToplevel => {
                    xdg.ack_configure(first);
                    let pointer = seat.get_pointer(&handle, ());
                    pointer.set_cursor(0, Some(&surface), 0, 0);
                }
                Wrong::BufferItsScaleDoesNotDivide => {
                    xdg.ack_configure(first);
                    surface.set_buffer_scale(2);
                    surface.attach(Some(&buffer(63)), 0, 0);
                    surface.commit();
                }
                Wrong::RoleOnABuffer => {
                    let held = wl_compositor.create_surface(&handle, ());
                    held.attach(Some(&buffer(64)), 0, 0);
                    held.commit();
                    let _refused = base.get_xdg_surface(&held, &handle, ());
                }
            }
            queue.roundtrip(&mut bound_globals).is_err()
        }
    }
}
