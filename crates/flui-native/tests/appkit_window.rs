//! The AppKit window against the window conformance checks of `flui-testing`,
//! with AppKit's own answers as the readback.
//!
//! Its own harness: AppKit windows are built on the main thread, which a
//! libtest worker is not. The cases build wherever the macOS target is
//! type-checked; they run only on a Mac. Started with
//! `FLUI_APPKIT_ACTIVATION_PEER` set, the binary is instead the other
//! application of the activation case.

fn main() {
    #[cfg(target_os = "macos")]
    {
        if std::env::var_os(cases::ACTIVATION_PEER).is_some() {
            cases::activation_peer();
            return;
        }
        exceptions::are_told();
        let mut arguments = libtest_mimic::Arguments::from_args();
        // One thread: the cases run on the main thread.
        arguments.test_threads = Some(1);
        let trials = cases::CASES
            .iter()
            .map(|&(name, case)| {
                libtest_mimic::Trial::test(name, move || {
                    case();
                    Ok(())
                })
            })
            .collect();
        libtest_mimic::run(&arguments, trials).exit();
    }
}

// A window carried from one run to the next.
#[cfg(target_os = "macos")]
#[path = "support/placement.rs"]
mod placement;

#[cfg(target_os = "macos")]
#[path = "appkit_window/application.rs"]
mod application;
#[cfg(target_os = "macos")]
#[path = "appkit_window/drags_out.rs"]
mod drags_out;
#[cfg(target_os = "macos")]
#[path = "appkit_window/drops.rs"]
mod drops;
#[cfg(target_os = "macos")]
#[path = "appkit_window/exceptions.rs"]
mod exceptions;
#[cfg(target_os = "macos")]
#[path = "appkit_window/native_views.rs"]
mod native_views;
#[cfg(target_os = "macos")]
#[path = "appkit_window/popups.rs"]
mod popups;

#[cfg(target_os = "macos")]
mod cases {
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use flui_foundation::geometry::{Size, WindowMetrics};
    use flui_native::testing::appkit;
    use flui_native::{HostWindow, MacOSPlatform, Platform as _};
    use flui_platform::{
        CloseDecision, PlatformWindow, WindowCommand, WindowMaterial, WindowOptions,
    };
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_testing::window_conformance::{self, Readback, WindowFixture};
    use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSView,
        NSVisualEffectMaterial, NSVisualEffectView, NSWindow, NSWindowOcclusionState, NSWorkspace,
    };

    use super::placement::{self, Place};
    use super::{application, drags_out, drops, native_views, popups};

    pub(super) const CASES: &[(&str, fn())] = &[
        (
            "a_quit_is_asked_of_the_application_and_ends_the_loop_on_its_consent",
            application::a_quit_is_asked_of_the_application_and_ends_the_loop_on_its_consent,
        ),
        (
            "application::the_standard_menus_are_there_while_the_loop_runs",
            application::the_standard_menus_are_there_while_the_loop_runs,
        ),
        (
            "application::the_bar_has_the_entries_of_the_window_in_front",
            application::the_bar_has_the_entries_of_the_window_in_front,
        ),
        (
            "a_link_reaches_the_running_application",
            application::a_link_reaches_the_running_application,
        ),
        (
            "a_document_reaches_the_running_application",
            application::a_document_reaches_the_running_application,
        ),
        ("the_appkit_window_conforms", the_appkit_window_conforms),
        (
            "a_window_opens_where_the_last_run_left_it",
            a_window_opens_where_the_last_run_left_it,
        ),
        (
            "a_window_zoomed_before_full_screen_returns_to_normal",
            a_window_zoomed_before_full_screen_returns_to_normal,
        ),
        (
            "a_window_sent_to_normal_takes_a_fixed_size_in_the_same_turn",
            a_window_sent_to_normal_takes_a_fixed_size_in_the_same_turn,
        ),
        (
            "a_window_heading_out_of_full_screen_cannot_be_fixed_in_size",
            a_window_heading_out_of_full_screen_cannot_be_fixed_in_size,
        ),
        (
            "a_newer_mode_drops_a_fixed_size_held_for_normal",
            a_newer_mode_drops_a_fixed_size_held_for_normal,
        ),
        (
            "a_window_behind_a_backdrop_still_reports_its_frames",
            a_window_behind_a_backdrop_still_reports_its_frames,
        ),
        (
            "one_redraw_is_one_frame_request",
            one_redraw_is_one_frame_request,
        ),
        (
            "a_redraw_from_another_thread_is_queued_without_waiting",
            a_redraw_from_another_thread_is_queued_without_waiting,
        ),
        (
            "a_surface_target_keeps_its_view_and_releases_it_on_main",
            a_surface_target_keeps_its_view_and_releases_it_on_main,
        ),
        (
            "a_minimized_window_is_still_shown",
            a_minimized_window_is_still_shown,
        ),
        (
            "a_minimized_window_returns_to_the_size_it_was_last_asked_for",
            a_minimized_window_returns_to_the_size_it_was_last_asked_for,
        ),
        (
            "a_size_outside_the_constraints_is_held_to_them",
            a_size_outside_the_constraints_is_held_to_them,
        ),
        (
            "a_closed_window_frees_its_view",
            a_closed_window_frees_its_view,
        ),
        (
            "a_close_the_handler_refuses_keeps_the_window",
            a_close_the_handler_refuses_keeps_the_window,
        ),
        (
            "a_window_is_unseen_until_its_first_frame_is_presented",
            a_window_is_unseen_until_its_first_frame_is_presented,
        ),
        (
            "the_window_sets_the_cursor_it_is_asked_for",
            the_window_sets_the_cursor_it_is_asked_for,
        ),
        (
            "a_control_click_is_a_secondary_click",
            a_control_click_is_a_secondary_click,
        ),
        (
            "keys_reach_the_window_with_their_modifiers_and_repeat",
            keys_reach_the_window_with_their_modifiers_and_repeat,
        ),
        (
            "the_content_hears_a_key_before_the_menu_bar",
            the_content_hears_a_key_before_the_menu_bar,
        ),
        (
            "the_pointer_entering_and_leaving_reaches_the_view",
            the_pointer_entering_and_leaving_reaches_the_view,
        ),
        (
            "each_display_is_named_as_appkit_names_its_screen",
            each_display_is_named_as_appkit_names_its_screen,
        ),
        (
            "each_display_reports_the_colour_appkit_reports",
            each_display_reports_the_colour_appkit_reports,
        ),
        (
            "the_keyboard_layout_is_read_and_its_change_heard",
            the_keyboard_layout_is_read_and_its_change_heard,
        ),
        (
            "drags_out::a_drag_out_of_a_window_starts_from_its_press_and_ends_once",
            drags_out::a_drag_out_of_a_window_starts_from_its_press_and_ends_once,
        ),
        (
            "drops::a_drop_is_answered_by_the_target_and_read_after_it",
            drops::a_drop_is_answered_by_the_target_and_read_after_it,
        ),
        (
            "drops::a_drag_over_a_menu_is_its_windows",
            drops::a_drag_over_a_menu_is_its_windows,
        ),
        (
            "native_views::a_view_stands_where_the_frame_has_it_and_takes_its_presses",
            native_views::a_view_stands_where_the_frame_has_it_and_takes_its_presses,
        ),
        (
            "native_views::the_keyboard_goes_to_a_view_and_comes_back",
            native_views::the_keyboard_goes_to_a_view_and_comes_back,
        ),
        (
            "native_views::tab_goes_through_the_fields_of_a_view",
            native_views::tab_goes_through_the_fields_of_a_view,
        ),
        (
            "native_views::a_view_is_shown_to_assistive_technologies_or_not",
            native_views::a_view_is_shown_to_assistive_technologies_or_not,
        ),
        (
            "native_views::a_view_shows_its_own_cursor",
            native_views::a_view_shows_its_own_cursor,
        ),
        (
            "popups::a_menu_goes_past_the_edge_in_a_panel_that_is_never_key",
            popups::a_menu_goes_past_the_edge_in_a_panel_that_is_never_key,
        ),
        (
            "popups::a_press_on_a_menu_is_its_input",
            popups::a_press_on_a_menu_is_its_input,
        ),
        (
            "popups::a_press_outside_takes_a_menu_away",
            popups::a_press_outside_takes_a_menu_away,
        ),
        (
            "popups::a_press_held_on_a_menu_ends_with_it",
            popups::a_press_held_on_a_menu_ends_with_it,
        ),
        (
            "popups::a_menu_moves_and_hides_with_its_window",
            popups::a_menu_moves_and_hides_with_its_window,
        ),
        (
            "popups::a_menu_is_moved_and_keeps_the_scale_of_its_window",
            popups::a_menu_is_moved_and_keeps_the_scale_of_its_window,
        ),
        (
            "popups::a_kept_menu_outlives_its_window",
            popups::a_kept_menu_outlives_its_window,
        ),
        // Last: one that fails before the other application yields leaves
        // this one behind, where a later case in the same process would
        // start.
        (
            "an_activation_from_behind_follows_the_systems_answer",
            an_activation_from_behind_follows_the_systems_answer,
        ),
    ];

    /// The snapshot names a display the way System Settings does, from
    /// `NSScreen.localizedName`, screen by screen in AppKit's order.
    fn each_display_is_named_as_appkit_names_its_screen() {
        use objc2_app_kit::NSScreen;

        let mtm = MainThreadMarker::new().expect("the cases run on the main thread");
        let platform = MacOSPlatform::try_new().expect("the AppKit platform");
        let snapshot = platform.display_snapshot().expect("a display snapshot");
        let names: Vec<String> = NSScreen::screens(mtm)
            .iter()
            .map(|screen| screen.localizedName().to_string())
            .collect();
        let published: Vec<&str> = snapshot
            .displays()
            .iter()
            .map(|display| display.name.as_str())
            .collect();
        assert_eq!(published, names, "the snapshot's display names");
    }

    /// The snapshot gives each display the colour its screen reports: Display
    /// P3 where AppKit says the screen can show it, and high range at the
    /// screen's potential headroom where that is over white. The values are
    /// printed, so a run records what this machine's screens report.
    fn each_display_reports_the_colour_appkit_reports() {
        use flui_platform::{ColorGamut, DisplayColor, Headroom};
        use objc2_app_kit::{NSDisplayGamut, NSScreen};

        let mtm = MainThreadMarker::new().expect("the cases run on the main thread");
        let platform = MacOSPlatform::try_new().expect("the AppKit platform");
        let snapshot = platform.display_snapshot().expect("a display snapshot");
        let screens = NSScreen::screens(mtm);
        assert_eq!(
            snapshot.displays().len(),
            screens.len(),
            "one display a screen"
        );
        for (display, screen) in snapshot.displays().iter().zip(screens.iter()) {
            let p3 = screen.canRepresentDisplayGamut(NSDisplayGamut::P3);
            let potential = screen.maximumPotentialExtendedDynamicRangeColorComponentValue();
            let current = screen.maximumExtendedDynamicRangeColorComponentValue();
            println!(
                "{}: p3 {p3}, potential EDR {potential}, current EDR {current}, published {:?}",
                display.name, display.color
            );
            let gamut = if p3 {
                ColorGamut::DisplayP3
            } else {
                ColorGamut::Srgb
            };
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a screen's headroom is a small multiple of white"
            )]
            let expected = if potential > 1.0 {
                DisplayColor::High(
                    gamut,
                    Ok(Headroom::try_new(potential as f32).expect("a finite headroom over white")),
                )
            } else {
                DisplayColor::Standard(gamut)
            };
            assert_eq!(
                display.color,
                Ok(expected),
                "{}: the published colour",
                display.name
            );
        }
    }

    /// The host reads the current keyboard layout's localized name, which a
    /// Mac always has, and calls the layout callback once Text Input Sources'
    /// notice that the selected source changed reaches the run loop. The
    /// notice is posted here rather than caused by switching the input
    /// source, which would change the machine's settings: the case shows the
    /// loop hears the notification, not that a switch posts it. With the
    /// table's input position `Absent` the read is empty and the callback is
    /// dropped unheard, so both assertions fail; that red run is owed on a
    /// Mac.
    #[expect(
        unsafe_code,
        reason = "posting a distributed notification, an `unsafe` method of its centre"
    )]
    fn the_keyboard_layout_is_read_and_its_change_heard() {
        use std::cell::Cell;

        use flui_native::testing::keyboard_layout;
        use objc2_foundation::{NSDistributedNotificationCenter, NSString};

        let mtm = MainThreadMarker::new().expect("the cases run on the main thread");
        let _app = launched(mtm);
        let platform = MacOSPlatform::try_new().expect("the AppKit platform");
        let layout = keyboard_layout::current(&platform);
        println!("keyboard layout: {layout:?}");
        assert!(!layout.is_empty(), "the current keyboard layout has a name");

        let heard = Rc::new(Cell::new(0_u32));
        let counted = Rc::clone(&heard);
        keyboard_layout::on_change(&platform, Box::new(move || counted.set(counted.get() + 1)));
        let name =
            NSString::from_str("com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged");
        // SAFETY: the notice carries no user info, so none of the wrong type.
        // Delivered immediately: the centre suspends delivery to an inactive
        // application otherwise.
        unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .postNotificationName_object_userInfo_deliverImmediately(&name, None, None, true);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while heard.get() == 0 && Instant::now() < deadline {
            appkit::run_for(Duration::from_millis(50));
        }
        assert!(
            heard.get() >= 1,
            "the layout callback heard the change once the run loop turned"
        );
    }

    /// The application as `MacOSPlatform::run` makes it before its loop: a
    /// regular application that has finished launching and is active, so its
    /// window can become key and enter full screen.
    pub(super) fn launched(mtm: MainThreadMarker) -> Retained<NSApplication> {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        take_the_front(&app);
        app
    }

    /// Bring `app` in front of every other application, as the start of
    /// `MacOSPlatform::run` does.
    fn take_the_front(app: &NSApplication) {
        #[expect(deprecated, reason = "the call `MacOSPlatform::run` makes")]
        app.activateIgnoringOtherApps(true);
    }

    /// The FLUI view an open FLUI window's raw handle names.
    #[expect(
        unsafe_code,
        reason = "the FLUI view behind an open AppKit window's raw window handle"
    )]
    pub(super) fn ns_view_of(window: &dyn HostWindow) -> Retained<NSView> {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

        let target = window.surface_target();
        let handle = target.window_handle().expect("a live AppKit window");
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            panic!("an AppKit window hands out an AppKit handle");
        };
        // SAFETY: an AppKit window's handle names its FLUI view, which the
        // open window's view hierarchy keeps alive; retaining it gives this
        // test its own reference on the main thread the cases run on.
        unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
            .expect("the handle names a view")
    }

    /// The AppKit window behind an open FLUI window's raw handle.
    pub(super) fn ns_window_of(window: &dyn HostWindow) -> Retained<NSWindow> {
        ns_view_of(window)
            .window()
            .expect("the FLUI view is in its window")
    }

    /// An AppKit window for the conformance checks. Dropping it closes the
    /// window and settles, so a case that fails part way leaves no window for
    /// the next one.
    pub(super) struct AppKitFixture {
        app: Retained<NSApplication>,
        pub(super) platform: MacOSPlatform,
        pub(super) window: Rc<dyn HostWindow>,
        pub(super) ns_window: Retained<NSWindow>,
        pub(super) handler: Rc<RecordingWindowHandler>,
        /// How many drawables the fixture presented into the window.
        presents: u64,
        /// The window that took the keyboard focus away
        /// (`take_focus_away`), closed with the fixture.
        focus_holder: Option<Rc<dyn HostWindow>>,
    }

    impl WindowFixture for AppKitFixture {
        fn window(&self) -> Rc<dyn PlatformWindow> {
            Rc::clone(&self.window) as Rc<dyn PlatformWindow>
        }

        fn readback(&self) -> Readback {
            let ns_window = &self.ns_window;
            let miniaturized = ns_window.isMiniaturized();
            let content = ns_window.contentRectForFrameRect(ns_window.frame());
            let metrics = (!miniaturized)
                .then(|| {
                    WindowMetrics::from_logical(
                        Size::new(content.size.width, content.size.height),
                        flui_foundation::geometry::DevicePixelRatio::try_new(
                            ns_window.backingScaleFactor(),
                        )
                        .expect("AppKit's backing scale is a ratio a screen has"),
                    )
                    .ok()
                })
                .flatten();
            let focused = ns_window.isKeyWindow();
            Readback {
                metrics,
                focused,
                active: focused && self.app.isActive(),
                // Shown, as `WindowState::visible` means it: on screen, or in
                // the Dock, where AppKit does not call it `isVisible`.
                visible: ns_window.isVisible() || miniaturized,
                occluded: Some(
                    !ns_window
                        .occlusionState()
                        .contains(NSWindowOcclusionState::Visible),
                ),
                material: self.material(),
            }
        }

        fn settle(&mut self) {
            // Until the snapshot stops moving: a mode change animates for
            // most of a second, and a full-screen transition can go most of
            // one without publishing.
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut last = self.window.state().revision;
            let mut quiet_since = Instant::now();
            while Instant::now() < deadline {
                appkit::run_for(Duration::from_millis(50));
                let now = self.window.state().revision;
                if now == last {
                    if quiet_since.elapsed() >= Duration::from_secs(1) {
                        return;
                    }
                } else {
                    last = now;
                    quiet_since = Instant::now();
                }
            }
        }

        /// The window system's own close, the title bar's close button: the
        /// checks reach it only for a window that does not take
        /// `WindowCommand::Close`. Cleanup is `Drop`'s.
        fn close(&mut self) {
            self.ns_window.performClose(None);
            self.settle();
        }

        /// The AppKit input table: an AppKit window hands the system no input
        /// region.
        fn input_capabilities(&self) -> flui_platform::input::capabilities::InputCapabilities {
            flui_native::input::availability::macos()
        }

        /// The checks run on the main thread, where an AppKit window's target
        /// hands out its view.
        fn has_native_surface(&self) -> bool {
            true
        }

        /// Drawables presented into the window's own layer the way wgpu's
        /// Metal backend presents them: each from the layer's `nextDrawable`,
        /// by a command buffer's `presentDrawable:`. Metal reports a shown
        /// drawable on a thread of its own, so the frames go out over a few
        /// refreshes before the window asks for its next frame.
        #[expect(unsafe_code, reason = "the backing layer of the window's FLUI view")]
        fn present_and_request_frame(&mut self) -> Option<flui_platform::FrameRequest> {
            use objc2::runtime::{AnyObject, ProtocolObject};
            use objc2_metal::{
                MTLCommandBuffer as _, MTLCommandQueue as _, MTLCreateSystemDefaultDevice,
                MTLDevice as _, MTLDrawable, MTLPixelFormat,
            };
            use objc2_quartz_core::CAMetalLayer;

            let view = ns_view_of(self.window.as_ref());
            // SAFETY: `layer` answers the live view's backing layer.
            let layer: Option<Retained<AnyObject>> = unsafe { objc2::msg_send![&*view, layer] };
            let layer = layer
                .expect("the FLUI view is layer-backed")
                .downcast::<CAMetalLayer>()
                .expect("the FLUI view's layer is a CAMetalLayer");
            let device = MTLCreateSystemDefaultDevice().expect("a Metal device");
            layer.setDevice(Some(&device));
            layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
            let queue = device.newCommandQueue().expect("a Metal command queue");
            let target = self.window.surface_target();
            for _ in 0..10 {
                let drawable = layer.nextDrawable().expect("a drawable");
                self.presents += 1;
                target.pre_present_notify(
                    Some(flui_testing::window_conformance::fixture_frame(
                        self.presents,
                    )),
                    flui_platform::SwapChainStatistics::None,
                );
                let buffer = queue.commandBuffer().expect("a Metal command buffer");
                buffer.presentDrawable(ProtocolObject::<dyn MTLDrawable>::from_ref(&*drawable));
                buffer.commit();
                appkit::run_for(Duration::from_millis(20));
            }
            self.handler.take_calls();
            self.window.request_redraw();
            // Until the request arrives, not until the window settles: the
            // checks time its stamps against their reading as this returns,
            // and a settle waits a quiet second after it.
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut request = None;
            while request.is_none() && Instant::now() < deadline {
                appkit::run_for(Duration::from_millis(10));
                request = self
                    .handler
                    .take_calls()
                    .into_iter()
                    .rev()
                    .find_map(|call| match call {
                        HandlerCall::FrameRequested(request) => Some(request),
                        _ => None,
                    });
            }
            if let Some(request) = request {
                eprintln!(
                    "the next frame request: vsync {:?}, presented {:?}",
                    request.vsync, request.presented
                );
            }
            request
        }

        /// No reading: whether the mouse is detached from the cursor
        /// (`CGAssociateMouseAndMouseCursorPosition`) is a setting Quartz
        /// writes and never answers, and `CGGetLastMouseDelta` reports motion
        /// whether or not the mouse is attached. The grab check keeps to the
        /// snapshot.
        fn held_grab(&self) -> Option<flui_platform::CursorGrab> {
            None
        }

        /// Another AppKit window of the platform is made key, as a click in
        /// it would; `false` where the window under test is not key to lose
        /// it (the test process is not the active application). On a Mac it
        /// would show the window under test resigning key, its lock let go
        /// (`windowDidResignKey:`) and its snapshot holding no grab.
        fn take_focus_away(&mut self) -> bool {
            if !self.ns_window.isKeyWindow() {
                return false;
            }
            let other = self
                .platform
                .open_window(
                    WindowOptions::default().title("focus holder"),
                    RecordingWindowHandler::new() as _,
                )
                .expect("a second AppKit window opens");
            ns_window_of(other.as_ref()).makeKeyAndOrderFront(None);
            self.focus_holder = Some(other);
            self.settle();
            !self.ns_window.isKeyWindow()
        }
    }

    impl Drop for AppKitFixture {
        fn drop(&mut self) {
            // A window the checks closed already is closed; any other refusal
            // is logged, so a case already unwinding keeps its first failure.
            if let Some(other) = self.focus_holder.take() {
                other.close_for_cleanup();
            }
            self.window.close_for_cleanup();
            self.settle();
        }
    }

    impl AppKitFixture {
        /// The contract's material AppKit draws behind the window: an
        /// `NSVisualEffectView` with the window-background material as the
        /// lowest view of the content view is `System`, another material has
        /// no name here, and no effect view is `Opaque`.
        fn material(&self) -> Option<WindowMaterial> {
            let lowest = self.ns_window.contentView()?.subviews().firstObject()?;
            match lowest.downcast::<NSVisualEffectView>() {
                Ok(effect) => (effect.material() == NSVisualEffectMaterial::WindowBackground)
                    .then_some(WindowMaterial::System),
                Err(_) => Some(WindowMaterial::Opaque),
            }
        }
    }

    /// A shown AppKit window, settled.
    fn open(title: &str) -> AppKitFixture {
        open_with(|_| WindowOptions::default().title(title))
    }

    /// A shown AppKit window with the options `options` gives for its platform,
    /// settled.
    pub(super) fn open_with(
        options: impl FnOnce(&MacOSPlatform) -> WindowOptions,
    ) -> AppKitFixture {
        let mtm = MainThreadMarker::new().expect("the cases run on the main thread");
        let app = launched(mtm);
        let platform = MacOSPlatform::try_new().expect("the AppKit platform");
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(options(&platform), Rc::clone(&handler) as _)
            .expect("an AppKit window opens");
        let ns_window = ns_window_of(window.as_ref());
        let mut fixture = AppKitFixture {
            app,
            platform,
            window,
            ns_window,
            handler,
            presents: 0,
            focus_holder: None,
        };
        fixture.settle();
        fixture
    }

    fn the_appkit_window_conforms() {
        let mut fixture = open("window conformance");
        window_conformance::assert_conforms(&mut fixture);
    }

    /// A window left normal, zoomed or full screen opens in the next run in
    /// that mode, over the size and place it had in normal mode: a window in
    /// full screen has no title bar, and what it returns to has one.
    fn a_window_opens_where_the_last_run_left_it() {
        use flui_platform::WindowMode::{Fullscreen, Maximized, Normal};

        for left_in in [Normal, Maximized, Fullscreen] {
            let mut last = open_with(|platform| placement::first_run(platform));
            let was = Place::of(&last.platform, &last.window.state());
            if left_in != Normal {
                last.window
                    .admit_and_apply(WindowCommand::SetMode(left_in))
                    .unwrap_or_else(|refusal| panic!("SetMode({left_in:?}): {refusal:?}"));
                last.settle();
            }
            let left = last.window.state();
            assert_eq!(left.mode, left_in);
            Place::of(&last.platform, &left).assert_same(&was, "left");
            let stored = placement::remember(&last.platform, &left);
            drop(last);

            let mut next = open_with(|platform| placement::next_run(platform, &stored));
            let state = next.window.state();
            assert_eq!(state.mode, left_in, "opened in the mode it was left in");
            Place::of(&next.platform, &state).assert_same(&was, "opened");
            if left_in != Normal {
                next.window
                    .admit_and_apply(WindowCommand::SetMode(Normal))
                    .unwrap_or_else(|refusal| panic!("SetMode(Normal): {refusal:?}"));
                next.settle();
            }
            let state = next.window.state();
            assert_eq!(state.mode, Normal);
            Place::of(&next.platform, &state).assert_same(&was, "in normal mode");
        }
    }

    /// A redraw asked for on another thread is queued for the main thread,
    /// not waited for: the asking thread is done while the main thread is
    /// still joined on it, and the frame arrives once AppKit runs again.
    fn a_redraw_from_another_thread_is_queued_without_waiting() {
        let fixture = open("redraw from another thread");
        let frames = |handler: &RecordingWindowHandler| {
            handler
                .take_calls()
                .iter()
                .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
                .count()
        };

        fixture.handler.take_calls();
        appkit::run_for(Duration::from_millis(500));
        assert_eq!(
            frames(&fixture.handler),
            0,
            "a settled window asks for no frame of its own"
        );

        let requester = fixture.window.redraw_requester();
        std::thread::spawn(move || requester.request_redraw())
            .join()
            .expect("the asking thread");
        assert_eq!(
            frames(&fixture.handler),
            0,
            "no frame runs before the main thread runs AppKit"
        );
        appkit::run_for(Duration::from_millis(500));
        assert!(
            frames(&fixture.handler) >= 1,
            "the redraw asked for on another thread produced no frame request"
        );
    }

    /// A backdrop material puts an `NSVisualEffectView` under FLUI's view; the view keeps its own layer, and
    /// the frames drawn into it are still reported shown where the window
    /// says it reports presentation.
    fn a_window_behind_a_backdrop_still_reports_its_frames() {
        let mut fixture = open("presented behind a backdrop");
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMaterial(WindowMaterial::System))
            .unwrap_or_else(|refusal| panic!("SetMaterial(System) was refused: {refusal:?}"));
        fixture.settle();
        assert_eq!(fixture.material(), Some(WindowMaterial::System));
        let claimed = fixture.window.state().capabilities.reports_presentation();
        let request = fixture
            .present_and_request_frame()
            .expect("the window asks for a frame");
        // A display that never tells (a hypervisor's guest) reports nothing
        // behind a backdrop or anywhere, as the window says.
        assert_eq!(
            request.presented.is_some(),
            claimed.is_available(),
            "a frame shown behind a backdrop, where presentation feedback is {claimed:?}: \
             {request:?}"
        );
    }

    /// A redraw is one frame request: the view's layer asks it for content
    /// once per display pass, whichever of AppKit's routes reaches it.
    fn one_redraw_is_one_frame_request() {
        let fixture = open("one frame per redraw");
        let frames = |handler: &RecordingWindowHandler| {
            handler
                .take_calls()
                .iter()
                .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
                .count()
        };
        for _ in 0..3 {
            fixture.handler.take_calls();
            fixture.window.request_redraw();
            appkit::run_for(Duration::from_millis(300));
            assert_eq!(
                frames(&fixture.handler),
                1,
                "one redraw asked for one frame"
            );
        }
    }

    /// A surface target holds a reference of its own to its window's view, so
    /// a renderer that outlives the window holds no dangling view; dropped on
    /// another thread, it gives that reference back in a later turn of the
    /// main queue, not on the dropping thread.
    #[expect(
        unsafe_code,
        reason = "the view behind the target's raw handle, and its retain count"
    )]
    fn a_surface_target_keeps_its_view_and_releases_it_on_main() {
        use objc2::msg_send;
        use objc2::rc::autoreleasepool;
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

        // SAFETY: `retainCount` on a live view, on the main thread.
        let count = |view: &NSView| -> usize { unsafe { msg_send![view, retainCount] } };
        let (target, view) = autoreleasepool(|_| {
            let fixture = open("surface target outlives its window");
            let view = {
                let target = fixture.window.surface_target();
                let handle = target.window_handle().expect("an open window's handle");
                let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                    panic!("an AppKit window hands out an AppKit handle");
                };
                // SAFETY: the handle names the window's FLUI view, which the
                // open window holds; it is retained on the main thread the
                // cases run on, so the counts below read a live view.
                unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
                    .expect("the handle names a view")
            };
            let before = count(&view);
            let target = fixture.window.surface_target();
            assert_eq!(
                count(&view),
                before + 1,
                "a surface target keeps its own reference to the view"
            );
            // Dropping the fixture closes the window and drops it.
            drop(fixture);
            (target, view)
        });
        autoreleasepool(|_| appkit::run_for(Duration::from_millis(500)));
        let held = count(&view);

        std::thread::spawn(move || drop(target))
            .join()
            .expect("the dropping thread");
        assert_eq!(
            count(&view),
            held,
            "the view was released on the thread that dropped the target"
        );
        autoreleasepool(|_| appkit::run_for(Duration::from_millis(500)));
        assert_eq!(
            count(&view),
            held - 1,
            "the main queue gave back the target's reference"
        );
    }

    /// A window in the Dock is still shown: AppKit reports it neither
    /// `isVisible` nor visible in its occlusion state, but the user sees it
    /// there, and a click brings it back.
    fn a_minimized_window_is_still_shown() {
        use flui_platform::WindowMode::Minimized;

        let mut fixture = open("minimized and shown");
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(Minimized))
            .unwrap_or_else(|refusal| panic!("SetMode(Minimized) was refused: {refusal:?}"));
        fixture.settle();

        let state = fixture.window.state();
        assert_eq!(state.mode, Minimized);
        assert!(state.visible, "a minimized window reads as shown");
    }

    /// A window resized while it is in the Dock takes the size there, and its
    /// snapshot says at once that it returns to it.
    fn a_minimized_window_returns_to_the_size_it_was_last_asked_for() {
        use flui_foundation::geometry::Size;
        use flui_platform::WindowMode::{Minimized, Normal};

        let mut fixture = open("resized while minimized");
        let asked = Size::new(360.0, 280.0);
        for command in [
            WindowCommand::SetMode(Minimized),
            WindowCommand::SetSize(flui_platform::WindowExtent::try_new(asked).expect("an extent")),
        ] {
            fixture
                .window
                .admit_and_apply(command.clone())
                .unwrap_or_else(|refusal| panic!("{command:?} was refused: {refusal:?}"));
            fixture.settle();
        }
        let state = fixture.window.state();
        assert_eq!(state.mode, Minimized);
        let normal = state.normal_geometry.expect("it returns somewhere");
        assert_eq!(normal.content_size(), asked);

        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(Normal))
            .unwrap_or_else(|refusal| panic!("SetMode(Normal) was refused: {refusal:?}"));
        fixture.settle();
        let state = fixture.window.state();
        assert_eq!(state.mode, Normal);
        assert_eq!(state.content_size, asked);
    }

    /// `Activate` while the application is in front makes the window key and
    /// asks for no attention. While another application is in front, one that
    /// handed this one no turn, it asks AppKit to bring the application
    /// forward, and the system decides ([`Answer`]). Whatever it decides, the
    /// window has the keyboard only while its application has the front, and
    /// an application left behind asks for the user's attention once, by the
    /// Dock icon. It asks for none when its window takes the keyboard before
    /// the system's answer is due (even if it loses it again), when the
    /// application comes forward, or when its window closes first, and an
    /// `Activate` made in front asks for none even when the application goes
    /// behind before the answer is due.
    ///
    /// Where the other application cannot take the front the case cannot
    /// verify, and fails when `FLUI_REQUIRE_APPKIT_FRONT` is set. It prints
    /// each answer of the system, which the nightly run keeps.
    fn an_activation_from_behind_follows_the_systems_answer() {
        use objc2::sel;
        use objc2_foundation::NSObjectProtocol as _;

        let mut fixture = open("activated from behind");
        let asked = attention_requests(|| activate(&mut fixture));
        assert!(fixture.app.isActive(), "the application is in front");
        assert!(
            fixture.ns_window.isKeyWindow(),
            "the window took the keyboard"
        );
        assert!(
            asked.is_empty(),
            "an application in front asks for no attention: {asked:?}"
        );

        if !NSRunningApplication::currentApplication()
            .respondsToSelector(sel!(activateFromApplication:options:))
        {
            cannot_verify("cooperative activation is macOS 14 on");
            return;
        }
        let mut peer = Peer::start();
        if !peer.take_the_front_from(&fixture.app) {
            cannot_verify("the other application did not take the front");
            return;
        }

        // The system's choice, and the window follows it.
        let (answer, asked) = ask_from_behind(&fixture.app, || {
            command(&fixture, WindowCommand::Activate);
        });
        assert_eq!(
            fixture.ns_window.isKeyWindow(),
            fixture.app.isActive(),
            "the window has the keyboard only with the front, which {} has",
            in_front()
        );
        assert_attention(answer, &asked, "one window asked");
        if !front_to(&mut peer, &fixture) {
            return;
        }

        // Hidden, then minimized, before the system's answer was due: a
        // window put away asks for no attention.
        let asked = attention_requests(|| {
            command(&fixture, WindowCommand::Activate);
            command(&fixture, WindowCommand::Hide);
            appkit::run_for(Duration::from_millis(600));
        });
        assert!(
            asked.is_empty(),
            "a hidden window asks for no attention: {asked:?}"
        );
        command(&fixture, WindowCommand::Show);
        fixture.settle();
        if !front_to(&mut peer, &fixture) {
            return;
        }
        let asked = attention_requests(|| {
            command(&fixture, WindowCommand::Activate);
            command(
                &fixture,
                WindowCommand::SetMode(flui_platform::WindowMode::Minimized),
            );
            appkit::run_for(Duration::from_millis(600));
        });
        assert!(
            asked.is_empty(),
            "a minimized window asks for no attention: {asked:?}"
        );
        command(
            &fixture,
            WindowCommand::SetMode(flui_platform::WindowMode::Normal),
        );
        fixture.settle();
        if !front_to(&mut peer, &fixture) {
            return;
        }

        // Two windows ask together: the application owes one request, and the
        // newer window put away leaves the older one's standing.
        let second = fixture
            .platform
            .open_window(
                WindowOptions::default().title("activated second"),
                RecordingWindowHandler::new() as _,
            )
            .expect("a second AppKit window opens");
        fixture.settle();
        if !front_to(&mut peer, &fixture) {
            return;
        }
        let (answer, asked) = ask_from_behind(&fixture.app, || {
            command(&fixture, WindowCommand::Activate);
            command_to(&*second, WindowCommand::Activate);
        });
        assert_attention(answer, &asked, "two windows of one application asked");
        if !front_to(&mut peer, &fixture) {
            return;
        }
        let (answer, asked) = ask_from_behind(&fixture.app, || {
            command(&fixture, WindowCommand::Activate);
            command_to(&*second, WindowCommand::Activate);
            command_to(&*second, WindowCommand::Hide);
        });
        assert_attention(answer, &asked, "the older window still asks");
        second.close_for_cleanup();
        fixture.settle();
        if !front_to(&mut peer, &fixture) {
            return;
        }

        // The window took the keyboard and lost it again before the system's
        // answer was due. The key-window notices are the delegate's own, sent
        // by hand: a real hand-over and back cannot be timed inside the wait.
        // An application left behind is what shows that they settle the
        // request; one that comes forward asks for nothing either way.
        let (answer, asked) = ask_from_behind(&fixture.app, || {
            command(&fixture, WindowCommand::Activate);
            key_window_notice(&fixture.ns_window, true);
            key_window_notice(&fixture.ns_window, false);
        });
        assert!(
            asked.is_empty(),
            "a window that took the keyboard meanwhile asks for no attention: {asked:?}, {answer:?}"
        );
        if !front_to(&mut peer, &fixture) {
            return;
        }

        // Granted before the system's answer was due: the other application
        // hands the front over, and the window takes the keyboard.
        let asked = attention_requests(|| {
            fixture
                .window
                .admit_and_apply(WindowCommand::Activate)
                .unwrap_or_else(|refusal| panic!("Activate was refused: {refusal:?}"));
            assert_eq!(
                peer.ask(&format!("front {}", std::process::id())),
                "fronted"
            );
            fixture.settle();
        });
        assert!(
            fixture.app.isActive(),
            "the other application handed the front over"
        );
        assert!(
            fixture.ns_window.isKeyWindow(),
            "the window took the keyboard"
        );
        assert!(
            asked.is_empty(),
            "an application that came forward asks for no attention: {asked:?}"
        );

        // In front when asked, behind before the system's answer was due: an
        // `Activate` the application in front made owes nothing.
        let mut behind = false;
        let asked = attention_requests(|| {
            command(&fixture, WindowCommand::Activate);
            behind = peer.take_the_front_from(&fixture.app);
            appkit::run_for(Duration::from_millis(600));
        });
        if !behind {
            cannot_verify("the other application did not take the front again");
            return;
        }
        assert!(
            asked.is_empty(),
            "an Activate made in front asks for no attention: {asked:?}"
        );

        // Closed before the system's answer was due.
        if !peer.take_the_front_from(&fixture.app) {
            cannot_verify("the other application did not take the front again");
            return;
        }
        let asked = attention_requests(|| {
            fixture
                .window
                .admit_and_apply(WindowCommand::Activate)
                .unwrap_or_else(|refusal| panic!("Activate was refused: {refusal:?}"));
            fixture.window.close_for_cleanup();
            appkit::run_for(Duration::from_millis(600));
        });
        assert!(
            asked.is_empty(),
            "a closed window asks for no attention: {asked:?}"
        );
    }

    /// The case cannot verify on this host: say so, and fail where the run
    /// must verify it (`FLUI_REQUIRE_APPKIT_FRONT`).
    fn cannot_verify(why: &str) {
        let front = in_front();
        assert!(
            std::env::var_os("FLUI_REQUIRE_APPKIT_FRONT").is_none(),
            "FLUI_REQUIRE_APPKIT_FRONT is set and {why}: {front} is in front"
        );
        eprintln!("CANNOT_VERIFY: {why}: {front} is in front");
    }

    /// The application the system has in front, for a message.
    fn in_front() -> String {
        NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map_or_else(
                || "no application".to_owned(),
                |app| {
                    let name = app.localizedName().map(|name| name.to_string());
                    format!(
                        "{} (process {})",
                        name.as_deref().unwrap_or("an application without a name"),
                        app.processIdentifier()
                    )
                },
            )
    }

    /// What the system answered an `Activate` made while another application
    /// is in front. AppKit returns no answer, and neither one is certain: the
    /// system "dynamically determines whether to grant activation state based
    /// on the context" (Apple, "Passing control from one app to another with
    /// cooperative activation"). On one hosted runner (macOS 26.7.3) the same
    /// binary found the other application still in front in one run and not
    /// in a later one.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        /// The application came forward this long after the first request.
        CameForward(Duration),
        /// It was behind for as long as the case watched.
        StayedBehind,
    }

    /// `asking` run while another application is in front, then AppKit until
    /// the system's answer is long due: the answer, and the requests for the
    /// user's attention made meanwhile.
    fn ask_from_behind(app: &NSApplication, asking: impl FnOnce()) -> (Answer, Vec<String>) {
        let mut answer = Answer::StayedBehind;
        let asked = attention_requests(|| {
            let start = Instant::now();
            asking();
            while start.elapsed() < Duration::from_millis(600) {
                appkit::run_for(Duration::from_millis(10));
                if answer == Answer::StayedBehind && app.isActive() {
                    answer = Answer::CameForward(start.elapsed());
                }
            }
        });
        eprintln!(
            "asked from behind: {answer:?}, attention {asked:?}, {} is in front",
            in_front()
        );
        (answer, asked)
    }

    /// Checks the requests for attention that go with `answer`: one from an
    /// application left behind, none from one that came forward before its
    /// request was due.
    #[track_caller]
    fn assert_attention(answer: Answer, asked: &[String], who: &str) {
        /// Below the host's wait for the answer (250 ms) by more than one
        /// turn of the loop that watches: an application that came forward
        /// later may have asked first, and coming forward ends the request.
        const IN_TIME: Duration = Duration::from_millis(200);

        match answer {
            Answer::StayedBehind => assert_eq!(
                asked,
                ["informational"],
                "{who}, and the application stayed behind: it asks for attention once"
            ),
            Answer::CameForward(after) if after < IN_TIME => assert!(
                asked.is_empty(),
                "{who}, and the application came forward after {after:?}: it asks for none"
            ),
            Answer::CameForward(after) => assert!(
                asked.len() <= 1,
                "{who}, and the application came forward after {after:?}: it asked {asked:?}"
            ),
        }
    }

    /// The window delegate's notice that the window became (`key`) or stopped
    /// being the key window, as AppKit sends it.
    #[expect(unsafe_code, reason = "the window delegate's key-window notices")]
    pub(super) fn key_window_notice(window: &NSWindow, key: bool) {
        use objc2::msg_send;
        use objc2_foundation::{NSNotification, NSString};

        let delegate = window.delegate().expect("the window has its delegate");
        let name = NSString::from_str(if key {
            "NSWindowDidBecomeKeyNotification"
        } else {
            "NSWindowDidResignKeyNotification"
        });
        // SAFETY: FLUI's window delegate implements both methods, each taking
        // the notification and returning nothing; the notification names no
        // object.
        unsafe {
            let notice = NSNotification::notificationWithName_object(&name, None);
            if key {
                let () = msg_send![&*delegate, windowDidBecomeKey: &*notice];
            } else {
                let () = msg_send![&*delegate, windowDidResignKey: &*notice];
            }
        }
    }

    /// `command` applied to the fixture's window.
    pub(super) fn command(fixture: &AppKitFixture, command: WindowCommand) {
        command_to(&*fixture.window, command);
    }

    /// `command` applied to `window`.
    pub(super) fn command_to(window: &dyn HostWindow, command: WindowCommand) {
        window
            .admit_and_apply(command.clone())
            .unwrap_or_else(|refusal| panic!("{command:?} was refused: {refusal:?}"));
    }

    /// The other application takes the front again where a step gave it to
    /// this one; `false` when it could not, after saying the case cannot
    /// verify, and the case then ends.
    #[must_use = "a case that cannot verify ends"]
    fn front_to(peer: &mut Peer, fixture: &AppKitFixture) -> bool {
        let fronted = peer.take_the_front_from(&fixture.app);
        if !fronted {
            cannot_verify("the other application did not take the front again");
        }
        fronted
    }

    /// `Activate` on the fixture's window, settled.
    fn activate(fixture: &mut AppKitFixture) {
        fixture
            .window
            .admit_and_apply(WindowCommand::Activate)
            .unwrap_or_else(|refusal| panic!("Activate was refused: {refusal:?}"));
        fixture.settle();
    }

    /// The requests for the user's attention the application made while
    /// `body` ran on this thread: the `kind` of each line
    /// `flui.window.activation` writes (`window::apple::macos::attention`).
    /// The identifier AppKit answered is not read: on macOS 27.0 it was 0 for
    /// every informational request, which another version need not repeat.
    fn attention_requests(body: impl FnOnce()) -> Vec<String> {
        let ((), log) = flui_testing::log_capture::capture(body);
        log.records()
            .iter()
            .filter(|record| record.target == "flui.window.activation")
            .map(|record| {
                record
                    .field("kind")
                    .expect("each line names its kind of request")
                    .trim_matches('"')
                    .to_owned()
            })
            .collect()
    }

    /// AppKit run until `done`, for 5 s at most: whether it is.
    pub(super) fn run_until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() && Instant::now() < deadline {
            appkit::run_for(Duration::from_millis(50));
        }
        done()
    }

    /// The environment variable that starts this binary as the other
    /// application of the activation case ([`activation_peer`]).
    pub(super) const ACTIVATION_PEER: &str = "FLUI_APPKIT_ACTIVATION_PEER";

    /// The other application of the activation case: a regular application
    /// with no window, answering its starter one line at a time. It says
    /// `ready` once launched; told `front <pid>`, while it is in front, it
    /// hands that process the front (`activateFromApplication:options:`) and
    /// says `fronted`. It ends when its input closes.
    pub(super) fn activation_peer() {
        use std::io::{BufRead as _, Write as _};
        use std::sync::mpsc::{self, TryRecvError};

        use objc2_app_kit::NSApplicationActivationOptions;

        let mtm = MainThreadMarker::new().expect("the peer runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut out = std::io::stdout().lock();
        let mut say = |line: &str| {
            writeln!(out, "{line}")
                .and_then(|()| out.flush())
                .expect("the starter reads the peer");
        };
        say("ready");
        loop {
            appkit::run_for(Duration::from_millis(20));
            match lines.try_recv() {
                Ok(line) => {
                    let to = line
                        .strip_prefix("front ")
                        .and_then(|pid| pid.parse::<i32>().ok())
                        .and_then(NSRunningApplication::runningApplicationWithProcessIdentifier);
                    match to {
                        Some(to) => {
                            to.activateFromApplication_options(
                                &NSRunningApplication::currentApplication(),
                                NSApplicationActivationOptions::empty(),
                            );
                            say("fronted");
                        }
                        None => say("no such application"),
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return,
            }
        }
    }

    /// This binary started again as [`activation_peer`]; killed when dropped.
    struct Peer {
        child: std::process::Child,
        input: std::process::ChildStdin,
        output: std::io::BufReader<std::process::ChildStdout>,
        app: Retained<NSRunningApplication>,
    }

    impl Peer {
        fn start() -> Self {
            use std::process::{Command, Stdio};

            let mut child = Command::new(std::env::current_exe().expect("this test binary"))
                .env(ACTIVATION_PEER, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("the other application starts");
            let input = child.stdin.take().expect("the peer's input is piped");
            let output =
                std::io::BufReader::new(child.stdout.take().expect("the peer's output is piped"));
            let pid = i32::try_from(child.id()).expect("a process id fits a pid_t");
            let mut app = None;
            let deadline = Instant::now() + Duration::from_secs(10);
            while app.is_none() && Instant::now() < deadline {
                appkit::run_for(Duration::from_millis(50));
                app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
            }
            let mut peer = Self {
                child,
                input,
                output,
                app: app.expect("the other application registers with the system"),
            };
            assert_eq!(peer.read(), "ready", "the other application launched");
            peer
        }

        /// Hand the peer the front from `app`, as a click on it would give it,
        /// and whether it took it within 5 s.
        fn take_the_front_from(&mut self, app: &NSApplication) -> bool {
            use objc2_app_kit::NSApplicationActivationOptions;

            if !app.isActive() && !self.app.isActive() {
                // A third application has the front, and only the one in front
                // hands it over.
                take_the_front(app);
                run_until(|| app.isActive());
            }
            self.app.activateFromApplication_options(
                &NSRunningApplication::currentApplication(),
                NSApplicationActivationOptions::empty(),
            );
            run_until(|| !app.isActive() && self.app.isActive())
        }

        /// The peer's next line.
        fn read(&mut self) -> String {
            use std::io::BufRead as _;

            let mut line = String::new();
            self.output
                .read_line(&mut line)
                .expect("the peer's output reads");
            line.trim_end().to_owned()
        }

        /// Tell the peer `line`, and its answer.
        fn ask(&mut self, line: &str) -> String {
            use std::io::Write as _;

            writeln!(self.input, "{line}")
                .and_then(|()| self.input.flush())
                .expect("the peer reads its input");
            self.read()
        }
    }

    impl Drop for Peer {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// A size outside the window's constraints is held to them, as a resize
    /// by the user is: AppKit itself applies a content size below the
    /// minimum.
    fn a_size_outside_the_constraints_is_held_to_them() {
        use flui_foundation::geometry::Size;
        use flui_platform::SizeConstraints;

        let mut fixture = open("size within the constraints");
        let min = Size::new(400.0, 300.0);
        // Inside the small screen of a hosted runner, where AppKit held the
        // content to 648 points high before the constraints.
        let max = Size::new(640.0, 480.0);
        fixture
            .window
            .admit_and_apply(WindowCommand::SetConstraints(
                SizeConstraints::try_new(Some(min), Some(max)).expect("finite limits"),
            ))
            .unwrap_or_else(|refusal| panic!("SetConstraints was refused: {refusal:?}"));
        for (asked, held) in [
            (Size::new(200.0, 100.0), min),
            (Size::new(2000.0, 2000.0), max),
            (Size::new(200.0, 2000.0), Size::new(400.0, 480.0)),
        ] {
            fixture
                .window
                .admit_and_apply(WindowCommand::SetSize(
                    flui_platform::WindowExtent::try_new(asked).expect("an extent"),
                ))
                .unwrap_or_else(|refusal| panic!("SetSize({asked:?}) was refused: {refusal:?}"));
            fixture.settle();
            assert_eq!(
                fixture.window.state().content_size,
                held,
                "SetSize({asked:?}) under {min:?}..{max:?}"
            );
        }
    }

    /// A window that closed and dropped, with no surface target left, takes
    /// its FLUI view with it once AppKit has run a turn.
    #[expect(unsafe_code, reason = "the view behind the window's raw handle")]
    fn a_closed_window_frees_its_view() {
        use objc2::rc::{Weak, autoreleasepool};
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

        let (view, window) = autoreleasepool(|_| {
            let fixture = open("a closed window frees its view");
            let target = fixture.window.surface_target();
            let handle = target.window_handle().expect("an open window's handle");
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                panic!("an AppKit window hands out an AppKit handle");
            };
            // SAFETY: the handle names the window's FLUI view, which the
            // open window holds; retained on the main thread the cases run
            // on, only to make the weak reference.
            let view = unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
                .expect("the handle names a view");
            let views = (
                Weak::from_retained(&view),
                Weak::from_retained(&fixture.ns_window),
            );
            drop(target);
            // Dropping the fixture closes the window and drops it.
            drop(fixture);
            views
        });
        autoreleasepool(|_| appkit::run_for(Duration::from_millis(500)));
        assert!(window.load().is_none(), "the closed NSWindow was freed");
        assert!(
            view.load().is_none(),
            "the closed window's FLUI view outlived it"
        );
    }

    /// The title bar's close button asks the handler each time: a window it
    /// keeps stays shown, and closes once it is let go.
    fn a_close_the_handler_refuses_keeps_the_window() {
        let mut fixture = open("a refused close");
        fixture
            .handler
            .react_to_close_request(|| CloseDecision::KeepOpen);
        fixture.close();
        assert_eq!(fixture.handler.count(&HandlerCall::CloseRequested), 1);
        assert_eq!(fixture.handler.count(&HandlerCall::Closed), 0);
        assert!(fixture.ns_window.isVisible(), "the kept window is shown");

        fixture
            .handler
            .react_to_close_request(|| CloseDecision::Close);
        fixture.close();
        assert_eq!(fixture.handler.count(&HandlerCall::CloseRequested), 2);
        assert_eq!(fixture.handler.count(&HandlerCall::Closed), 1);
        assert!(!fixture.ns_window.isVisible(), "the closed window is gone");
    }

    /// A window that waits for its first frame is ordered on screen unseen,
    /// with its alpha at zero, until the frame is presented.
    fn a_window_is_unseen_until_its_first_frame_is_presented() {
        use flui_platform::WindowReveal;

        let mtm = MainThreadMarker::new().expect("the cases run on the main thread");
        let _app = launched(mtm);
        let platform = MacOSPlatform::try_new().expect("the AppKit platform");
        let window = platform
            .open_window(
                WindowOptions::default()
                    .title("a first frame")
                    .reveal(WindowReveal::AfterFirstFrame),
                RecordingWindowHandler::new() as _,
            )
            .expect("an AppKit window opens");
        appkit::run_for(Duration::from_millis(200));
        let ns_window = ns_window_of(window.as_ref());
        assert!(ns_window.isVisible(), "the window is ordered on screen");
        assert_eq!(ns_window.alphaValue(), 0.0, "nobody sees it yet");
        window.reveal_after_first_frame();
        assert_eq!(ns_window.alphaValue(), 1.0, "its first frame shows it");
        window.close_for_cleanup();
        appkit::run_for(Duration::from_millis(100));
    }

    /// The window makes the cursor it is asked for the application's: a
    /// system one, one that shows nothing, and an image at its size and
    /// hotspot.
    fn the_window_sets_the_cursor_it_is_asked_for() {
        use flui_platform::{Cursor, CursorIcon, CursorImage};
        use objc2_app_kit::{NSCursor, NSEventType};

        let fixture = open("a cursor");
        let shown = |cursor: Cursor| {
            fixture.window.set_cursor(&cursor).expect("AppKit's cursor");
            NSCursor::currentCursor()
        };
        assert_eq!(shown(CursorIcon::Text.into()), NSCursor::IBeamCursor());
        let hidden = shown(Cursor::Hidden);
        assert_ne!(hidden, NSCursor::arrowCursor());
        assert_ne!(hidden, NSCursor::IBeamCursor());
        let image = CursorImage::try_new(8, 4, (6, 2), [255_u8; 8 * 4 * 4]).expect("its pixels");
        let shown_image = shown(Cursor::Image(image));
        let scale = fixture.ns_window.backingScaleFactor();
        let size = shown_image.image().size();
        assert_eq!((size.width * scale, size.height * scale), (8.0, 4.0));
        let spot = shown_image.hotSpot();
        assert_eq!((spot.x * scale, spot.y * scale), (6.0, 2.0));
        assert_eq!(shown(CursorIcon::Default.into()), NSCursor::arrowCursor());

        // A menu that closed over the window left the arrow, and AppKit asks the view which cursor
        // is its own.
        // Red-check:
        // ```diff
        // crates/flui-native/src/owner/apple/macos/content_view.rs
        // -            self.content().show_cursor_again();
        // +            drop(self.content());
        // ```
        assert_eq!(shown(CursorIcon::Text.into()), NSCursor::IBeamCursor());
        NSCursor::arrowCursor().set();
        let event = popups::crossing(NSEventType::CursorUpdate, &fixture.ns_window);
        ns_view_of(fixture.window.as_ref()).cursorUpdate(&event);
        assert_eq!(NSCursor::currentCursor(), NSCursor::IBeamCursor());
    }

    /// Control held at a primary press makes it a secondary click, as AppKit's own views read it:
    /// from the press to the release, whenever Control is let go.
    ///
    /// Red-check:
    /// ```diff
    /// crates/flui-native/src/input/apple/macos/events.rs
    /// -            self.control_click.read(reading)
    /// +            reading
    /// ```
    fn a_control_click_is_a_secondary_click() {
        use flui_platform::PlatformInput;
        use flui_platform::input::pointer::{PointerButton, PointerEvent};
        use objc2_app_kit::{NSEventModifierFlags, NSEventType};
        use objc2_foundation::NSPoint;

        let fixture = open("a control click");
        let view = ns_view_of(fixture.window.as_ref());
        let at = NSPoint::new(20.0, 20.0);
        let mouse = |held, kind| popups::mouse_under(held, kind, &fixture.ns_window, at);
        let none = NSEventModifierFlags::empty();
        for (held, button) in [
            (NSEventModifierFlags::Control, PointerButton::SECONDARY),
            (none, PointerButton::PRIMARY),
        ] {
            fixture.handler.take_calls();
            view.mouseDown(&mouse(held, NSEventType::LeftMouseDown));
            view.mouseDragged(&mouse(none, NSEventType::LeftMouseDragged));
            view.mouseUp(&mouse(none, NSEventType::LeftMouseUp));
            let heard: Vec<_> = (fixture.handler.inputs().iter())
                .filter_map(|input| match input {
                    PlatformInput::Pointer(PointerEvent::Down(down)) => Some(down.button()),
                    PlatformInput::Pointer(PointerEvent::Move(moved)) => {
                        assert!(moved.buttons.contains(button), "{moved:?}");
                        None
                    }
                    PlatformInput::Pointer(PointerEvent::Up(up)) => Some(up.button()),
                    _ => None,
                })
                .collect();
            assert_eq!(heard, [button, button]);
        }
    }

    /// The keys the window server sends the window reach its handler with
    /// what they mean, which key they are, the modifiers held and whether
    /// they repeat, after the window's own input capabilities.
    fn keys_reach_the_window_with_their_modifiers_and_repeat() {
        use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers};
        use flui_platform::{Availability, PlatformInput};
        use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
        use objc2_foundation::{NSPoint, NSString};

        /// `kVK_ANSI_K`.
        const K: u16 = 40;

        let fixture = open("keys");
        let inputs = fixture.handler.inputs();
        let Some(PlatformInput::Capabilities(capabilities)) = inputs.first() else {
            panic!("a window first hears what input it can have: {inputs:?}");
        };
        assert_eq!(capabilities.precise_scroll(), Availability::Native);
        assert_eq!(capabilities.trackpad_gestures(), Availability::Native);

        let view = ns_view_of(fixture.window.as_ref());
        let text = NSString::from_str("K");
        for (kind, repeats) in [
            (NSEventType::KeyDown, false),
            (NSEventType::KeyDown, true),
            (NSEventType::KeyUp, false),
        ] {
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::new(0.0, 0.0),
                NSEventModifierFlags::Shift,
                0.0,
                fixture.ns_window.windowNumber(),
                None,
                &text,
                &text,
                repeats,
                K,
            )
            .expect("AppKit makes a key event");
            if kind == NSEventType::KeyDown {
                view.keyDown(&event);
            } else {
                view.keyUp(&event);
            }
        }
        let keys: Vec<KeyEvent> = fixture
            .handler
            .inputs()
            .into_iter()
            .filter_map(|input| match input {
                PlatformInput::Keyboard(key) => Some(key),
                _ => None,
            })
            .collect();
        let states: Vec<KeyState> = keys.iter().map(|key| key.state).collect();
        assert_eq!(
            states,
            [
                KeyState::Down(KeyPress::First),
                KeyState::Down(KeyPress::AutoRepeat),
                KeyState::Up
            ]
        );
        for key in &keys {
            assert_eq!(key.key, Key::character("K"));
            assert_eq!(key.code, Code::KeyK);
            assert!(key.modifiers.contains(Modifiers::SHIFT), "{key:?}");
        }
    }

    /// A key equivalent is the content's first and the menu bar's next, an entry
    /// that copies presses Command-C, and a key nobody takes is heard once
    /// (ADR-0535 §3, §5).
    #[expect(unsafe_code, reason = "the action of the menu's entry")]
    fn the_content_hears_a_key_before_the_menu_bar() {
        use std::cell::Cell;

        use flui_platform::input::keyboard::{Key, KeyEvent, KeyState, Modifiers};
        use flui_platform::{DispatchEventResult, PlatformInput};
        use objc2::sel;
        use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem};
        use objc2_foundation::{NSPoint, NSString};

        let fixture = open("keys before menus");
        assert!(fixture.ns_window.isKeyWindow(), "the window is in front");
        let view = ns_view_of(fixture.window.as_ref());
        assert!(fixture.ns_window.makeFirstResponder(Some(&view)));
        let main = MainThreadMarker::new().expect("the cases run on the main thread");

        // An entry the user gave another key than Command-C.
        let copy = NSMenuItem::new(main);
        copy.setTitle(&NSString::from_str("Copy"));
        // SAFETY: `copy:` is an action, which takes the sender alone.
        unsafe { copy.setAction(Some(sel!(copy:))) };
        copy.setKeyEquivalent(&NSString::from_str("k"));
        let (bar, edit, column) = (NSMenu::new(main), NSMenu::new(main), NSMenuItem::new(main));
        edit.addItem(&copy);
        column.setSubmenu(Some(&edit));
        bar.addItem(&column);
        fixture.app.setMainMenu(Some(&bar));

        let command = |letter: &str, code: u16| {
            let letter = NSString::from_str(letter);
            NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown,
                NSPoint::new(0.0, 0.0),
                NSEventModifierFlags::Command,
                0.0,
                fixture.ns_window.windowNumber(),
                None,
                &letter,
                &letter,
                false,
                code,
            )
            .expect("AppKit makes a key event")
        };
        let heard = |from: usize| -> Vec<KeyEvent> {
            let keys = (fixture.handler.inputs().into_iter()).filter_map(|input| match input {
                PlatformInput::Keyboard(key) => Some(key),
                _ => None,
            });
            keys.skip(from).collect()
        };
        let (k, j) = (command("k", 0x28), command("j", 0x26));

        assert!(view.performKeyEquivalent(&k), "the entry took it");
        let keys = heard(0);
        let names: Vec<_> = keys.iter().map(|key| key.key.clone()).collect();
        assert_eq!(names, ["k", "c", "c"].map(Key::character));
        assert!(keys.iter().all(|key| key.modifiers == Modifiers::META));
        assert!(matches!(keys[1].state, KeyState::Down(_)));
        assert_eq!(keys[2].state, KeyState::Up);

        assert!(!view.performKeyEquivalent(&j), "nobody took it");
        view.keyDown(&j);
        assert_eq!(heard(3).len(), 1, "and it is heard once");

        fixture
            .handler
            .react_to_input(|_| DispatchEventResult::resolved(false, true));
        assert!(view.performKeyEquivalent(&command("k", 0x28)));
        let names: Vec<_> = heard(4).into_iter().map(|key| key.key).collect();
        assert_eq!(names, [Key::character("k")], "the menu bar is not asked");

        // A key that comes while the handler runs is the view's until the handler
        // left it.
        let (inside, late) = (view.clone(), command("k", 0x28));
        let answer = Rc::new(Cell::new(None));
        let answered = Rc::clone(&answer);
        fixture.handler.react_to_input(move |input| {
            if matches!(&input, PlatformInput::Keyboard(key) if key.key == Key::character("j")) {
                answered.set(Some(inside.performKeyEquivalent(&late)));
            }
            DispatchEventResult::default()
        });
        assert!(!view.performKeyEquivalent(&command("j", 0x26)));
        assert_eq!(answer.get(), Some(true), "it answers for the key");
        let names: Vec<_> = heard(5).into_iter().map(|key| key.key).collect();
        assert_eq!(names, ["j", "k", "c", "c"].map(Key::character));
        fixture.app.setMainMenu(None);
    }

    /// The tracking area's `mouseEntered:` and `mouseExited:` reach the view
    /// as the pointer entering and leaving it. Their events are no press:
    /// AppKit raises for `clickCount` on them, and an exception that crosses
    /// into Rust aborts the process, so the view reads them as what they are.
    #[expect(unsafe_code, reason = "the view behind the window's raw handle")]
    fn the_pointer_entering_and_leaving_reaches_the_view() {
        use flui_platform::PlatformInput;
        use flui_platform::input::pointer::PointerEvent;
        use objc2_app_kit::NSEventType;
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

        let fixture = open("the pointer enters and leaves");
        let target = fixture.window.surface_target();
        let handle = target.window_handle().expect("an open window's handle");
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            panic!("an AppKit window hands out an AppKit handle");
        };
        // SAFETY: the handle names the window's FLUI view, which the open
        // window holds for as long as the fixture lives, on the main thread
        // the cases run on.
        let view = unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
            .expect("the handle names a view");
        let before = fixture.handler.calls().len();
        for kind in [NSEventType::MouseEntered, NSEventType::MouseExited] {
            let event = popups::crossing(kind, &fixture.ns_window);
            if kind == NSEventType::MouseEntered {
                view.mouseEntered(&event);
            } else {
                view.mouseExited(&event);
            }
        }
        let crossings: Vec<bool> = fixture.handler.calls()[before..]
            .iter()
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Enter(_))) => Some(true),
                HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Leave(_))) => Some(false),
                _ => None,
            })
            .collect();
        assert_eq!(
            crossings,
            [true, false],
            "the pointer entered the view, then left it"
        );
        drop(target);
    }

    /// A window told to go back to normal from another mode and then to stop
    /// being resizable, in one turn, does both: the second command is
    /// admitted against the mode the first takes the window to, though
    /// AppKit's transition may still be animating, and the window ends
    /// normal, at its size before, and fixed in size. A fixed-size window
    /// reads as zoomed whatever its frame, so the frame is the witness. A
    /// window zoomed under full screen comes back zoomed, so its un-zoom
    /// comes before the fixed size.
    fn a_window_sent_to_normal_takes_a_fixed_size_in_the_same_turn() {
        use flui_platform::WindowMode::{Fullscreen, Maximized, Minimized, Normal};

        for from in [
            &[Maximized][..],
            &[Fullscreen],
            &[Minimized],
            &[Maximized, Fullscreen],
        ] {
            let mut fixture = open("normal and fixed in one turn");
            let normal = fixture.ns_window.frame();
            for &mode in from {
                fixture
                    .window
                    .admit_and_apply(WindowCommand::SetMode(mode))
                    .unwrap_or_else(|refusal| panic!("SetMode({mode:?}) was refused: {refusal:?}"));
                fixture.settle();
                assert_eq!(fixture.window.state().mode, mode);
            }

            fixture
                .window
                .admit_and_apply(WindowCommand::SetMode(Normal))
                .unwrap_or_else(|refusal| panic!("SetMode(Normal) from {from:?}: {refusal:?}"));
            fixture
                .window
                .admit_and_apply(WindowCommand::SetResizable(false))
                .unwrap_or_else(|refusal| {
                    panic!("SetResizable(false) after SetMode(Normal) from {from:?}: {refusal:?}")
                });
            fixture.settle();

            let state = fixture.window.state();
            assert_eq!(state.mode, Normal, "from {from:?}: the window ends normal");
            assert!(
                !state.resizable,
                "from {from:?}: the window ends fixed in size"
            );
            assert_eq!(
                fixture.ns_window.frame().size,
                normal.size,
                "from {from:?}: the window is back to its size before"
            );
        }
    }

    /// A window sent into full screen and back in one turn is still in full
    /// screen until the exit animates, and a full-screen window cannot be
    /// restyled: a fixed size is refused at admission, not left to fail.
    fn a_window_heading_out_of_full_screen_cannot_be_fixed_in_size() {
        use flui_platform::WindowMode::{Fullscreen, Normal};

        let mut fixture = open("out of full screen and fixed");
        for mode in [Fullscreen, Normal] {
            fixture
                .window
                .admit_and_apply(WindowCommand::SetMode(mode))
                .unwrap_or_else(|refusal| panic!("SetMode({mode:?}) was refused: {refusal:?}"));
        }
        let refusal = fixture
            .window
            .admit_and_apply(WindowCommand::SetResizable(false))
            .expect_err("a window still in full screen took a fixed size");
        assert!(
            refusal.unsupported().is_some(),
            "a fixed size is refused by the window's capabilities: {refusal:?}"
        );
        fixture.settle();

        let state = fixture.window.state();
        assert_eq!(state.mode, Normal, "the window ends normal");
        assert!(state.resizable, "the window stays resizable");
    }

    /// A fixed size held for the step to normal mode is dropped by a newer
    /// mode command: the window ends in that mode, still resizable.
    fn a_newer_mode_drops_a_fixed_size_held_for_normal() {
        use flui_platform::WindowMode::{Maximized, Minimized, Normal};

        let mut fixture = open("held fixed size dropped");
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(Minimized))
            .unwrap_or_else(|refusal| panic!("SetMode(Minimized) was refused: {refusal:?}"));
        fixture.settle();
        assert_eq!(fixture.window.state().mode, Minimized);

        for command in [
            WindowCommand::SetMode(Normal),
            WindowCommand::SetResizable(false),
            WindowCommand::SetMode(Maximized),
        ] {
            fixture
                .window
                .admit_and_apply(command.clone())
                .unwrap_or_else(|refusal| panic!("{command:?} was refused: {refusal:?}"));
        }
        fixture.settle();

        let state = fixture.window.state();
        assert_eq!(state.mode, Maximized, "the newest mode wins");
        assert!(state.resizable, "the held fixed size was dropped");
    }

    /// AppKit keeps a window's zoom under full screen and puts it back only
    /// after `windowDidExitFullScreen:`, so leaving for normal mode takes an
    /// un-zoom planned from the frame it comes back with.
    fn a_window_zoomed_before_full_screen_returns_to_normal() {
        use flui_platform::WindowMode::{Fullscreen, Maximized, Normal};

        let mut fixture = open("zoomed under full screen");
        for mode in [Maximized, Fullscreen, Normal] {
            fixture
                .window
                .admit_and_apply(WindowCommand::SetMode(mode))
                .unwrap_or_else(|refusal| panic!("SetMode({mode:?}) was refused: {refusal:?}"));
            fixture.settle();
            assert_eq!(fixture.window.state().mode, mode, "after SetMode({mode:?})");
        }
        assert!(
            !fixture.ns_window.isZoomed(),
            "AppKit kept the zoom of a window asked for normal mode"
        );
    }
}
