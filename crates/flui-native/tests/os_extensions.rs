//! An OS's extension of `HostWindow` reaches that OS's window and no other: a
//! window of another host has no view of it, so none of the view's commands
//! can reach it, and asking does not panic (ADR-0151 §8). A view's command
//! does what it says or answers why not. What a window is created with on one
//! OS (`WindowOptions::os_options`) is taken by that OS's host.
//!
//! The foreign windows are the headless host's. Its own harness: the cases
//! run on the process's main thread, which AppKit requires and a libtest
//! worker is not. The macOS cases build wherever the macOS target is
//! type-checked; they run only on a Mac.

fn main() {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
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

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod cases {
    use flui_native::{HostWindow, Platform};
    use flui_platform::WindowOptions;
    use flui_testing::window_commands::AdmitAndApply as _;

    /// Every case, by name.
    pub(crate) const CASES: &[(&str, fn())] = &[
        #[cfg(target_os = "windows")]
        (
            "the_windows_extension_has_no_view_of_another_hosts_window",
            the_windows_extension_has_no_view_of_another_hosts_window,
        ),
        #[cfg(target_os = "windows")]
        (
            "a_win32_window_opens_with_its_options",
            a_win32_window_opens_with_its_options,
        ),
        #[cfg(target_os = "windows")]
        (
            "a_win32_view_refuses_a_closed_window",
            a_win32_view_refuses_a_closed_window,
        ),
        #[cfg(target_os = "windows")]
        (
            "a_win32_title_bar_takes_its_colour",
            a_win32_title_bar_takes_its_colour,
        ),
        #[cfg(target_os = "macos")]
        (
            "the_macos_extension_has_no_view_of_another_hosts_window",
            the_macos_extension_has_no_view_of_another_hosts_window,
        ),
        #[cfg(target_os = "macos")]
        (
            "an_appkit_backdrop_goes_behind_the_content_and_comes_away",
            an_appkit_backdrop_goes_behind_the_content_and_comes_away,
        ),
        #[cfg(target_os = "macos")]
        (
            "appkit_window_commands_do_what_they_say_or_answer_closed",
            appkit_window_commands_do_what_they_say_or_answer_closed,
        ),
    ];

    fn hidden() -> WindowOptions {
        WindowOptions::default()
            .title("os extensions")
            .visible(false)
    }

    /// Runs `check` on a window of each host other than the OS's own, naming
    /// the host; fails if a host could not open one.
    fn with_foreign_windows(check: impl Fn(&str, &dyn HostWindow) + 'static) {
        let headless = flui_native::headless_platform();
        let window = headless
            .open_window(
                hidden(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("a headless window opens");
        check("headless", window.as_ref());
    }

    #[cfg(target_os = "windows")]
    fn the_windows_extension_has_no_view_of_another_hosts_window() {
        use flui_native::os::windows::WindowsWindowExt;

        with_foreign_windows(|host, window| {
            assert!(
                window.win32().is_none(),
                "a {host} window is not a Win32 window"
            );
        });

        let platform: Box<dyn Platform> =
            Box::new(flui_native::WindowsPlatform::try_new().expect("the Win32 platform"));
        let window = platform
            .open_window(
                hidden(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("a Win32 window opens");
        let win32 = window.win32().expect("a Win32 window has its view");
        assert!(
            win32.dpi().is_ok_and(|dpi| dpi > 0),
            "a live Win32 window has a DPI"
        );
        window.close_now();
    }

    /// The Win32 host opens a window with the corners and theme its options
    /// ask for, both read back from the desktop window manager. One of the two
    /// themes is not the user's, so a host that ignored the options would draw
    /// that window in the user's theme instead.
    #[cfg(target_os = "windows")]
    fn a_win32_window_opens_with_its_options() {
        use flui_native::os::windows::WindowsWindowExt;
        use flui_platform::window::os_options::{
            OsWindowOptions, Win32WindowOptions, WindowsCornerPreference, WindowsTheme,
        };

        let platform: Box<dyn Platform> =
            Box::new(flui_native::WindowsPlatform::try_new().expect("the Win32 platform"));
        for (corners, theme) in [
            (WindowsCornerPreference::DoNotRound, WindowsTheme::Dark),
            (WindowsCornerPreference::RoundSmall, WindowsTheme::Light),
        ] {
            let options = OsWindowOptions::default().windows(
                Win32WindowOptions::default()
                    .corner_preference(corners)
                    .theme(theme),
            );
            let window = platform
                .open_window(
                    hidden().os_options(options),
                    flui_testing::window_handler::RecordingWindowHandler::new(),
                )
                .expect("a Win32 window opens");
            let win32 = window.win32().expect("a Win32 window has its view");
            assert_eq!(win32.corner_preference(), Ok(corners));
            assert_eq!(win32.theme(), Ok(theme));
            window.close_now();
        }
    }

    /// A Win32 window's view answers why it did nothing: once the window is
    /// closed it reaches no handle, which the system may have given another
    /// window.
    #[cfg(target_os = "windows")]
    fn a_win32_view_refuses_a_closed_window() {
        use flui_native::os::windows::{Win32WindowError, WindowsWindowExt};
        use flui_platform::window::os_options::WindowsCornerPreference;
        use flui_platform::{Unsupported, UnsupportedReason};

        let platform: Box<dyn Platform> =
            Box::new(flui_native::WindowsPlatform::try_new().expect("the Win32 platform"));
        let window = platform
            .open_window(
                hidden(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("a Win32 window opens");
        let win32 = window.win32().expect("a Win32 window has its view");
        window.close_now();
        let closed = Err(Win32WindowError::Unsupported(Unsupported::new(
            UnsupportedReason::NoWindow,
        )));
        assert_eq!(
            win32.set_corner_preference(WindowsCornerPreference::DoNotRound),
            closed
        );
        assert_eq!(win32.dpi().map(drop), closed);
        assert_eq!(
            win32.set_title_bar_color(Some(flui_painting::styling::Color::rgb(0x20, 0x40, 0x60))),
            closed
        );
    }

    /// The title bar takes an opaque colour and gives the system's back for
    /// `None` on a live window, and refuses a colour with alpha, which it
    /// cannot draw; Windows 10 has no caption colour, and refuses. The
    /// desktop window manager does not read the caption colour back
    /// (`E_INVALIDARG`), so the `COLORREF` each colour becomes is checked
    /// beside the conversion, in `a_caption_colour_is_its_colorref`.
    #[cfg(target_os = "windows")]
    fn a_win32_title_bar_takes_its_colour() {
        use flui_native::os::windows::{Win32WindowError, WindowsWindowExt};
        use flui_painting::styling::Color;

        let platform: Box<dyn Platform> =
            Box::new(flui_native::WindowsPlatform::try_new().expect("the Win32 platform"));
        let window = platform
            .open_window(
                hidden(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("a Win32 window opens");
        let win32 = window.win32().expect("a Win32 window has its view");
        assert_eq!(
            win32.set_title_bar_color(Some(Color::rgba(0x12, 0x80, 0x90, 0x80))),
            Err(Win32WindowError::NotOpaque),
            "a title bar has no alpha"
        );
        match win32.set_title_bar_color(Some(Color::rgb(0x12, 0x80, 0x90))) {
            Ok(()) => assert_eq!(win32.set_title_bar_color(None), Ok(())),
            Err(Win32WindowError::Refused { .. }) => {
                eprintln!("skipped: this build of Windows has no caption colour");
            }
            Err(other) => panic!("a live window's caption colour: {other}"),
        }
        window.close_now();
    }

    #[cfg(target_os = "macos")]
    fn the_macos_extension_has_no_view_of_another_hosts_window() {
        use flui_native::os::macos::MacOSWindowExt;

        with_foreign_windows(|host, window| {
            assert!(
                window.appkit().is_none(),
                "a {host} window is not an AppKit window"
            );
        });
    }

    /// Whether `a` and `b` are one view.
    #[cfg(target_os = "macos")]
    fn same_view(a: &objc2_app_kit::NSView, b: &objc2_app_kit::NSView) -> bool {
        std::ptr::eq(std::ptr::from_ref(a), std::ptr::from_ref(b))
    }

    /// What AppKit holds of a window, read through the FLUI view its raw
    /// handle names.
    #[cfg(target_os = "macos")]
    struct AppKitTree {
        window: objc2::rc::Retained<objc2_app_kit::NSWindow>,
        flui_view: objc2::rc::Retained<objc2_app_kit::NSView>,
    }

    #[cfg(target_os = "macos")]
    impl AppKitTree {
        #[expect(
            unsafe_code,
            reason = "the FLUI view behind an open AppKit window's raw window handle"
        )]
        fn of(window: &dyn HostWindow) -> Self {
            use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

            let target = window.surface_target();
            let handle = target.window_handle().expect("a live AppKit window");
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                panic!("an AppKit window hands out an AppKit handle");
            };
            // SAFETY: an AppKit window's handle names its FLUI view, an
            // `NSView` the open window's view hierarchy keeps alive; retaining
            // it gives this test its own reference on the main thread the
            // cases run on.
            let flui_view = unsafe {
                objc2::rc::Retained::retain(handle.ns_view.as_ptr().cast::<objc2_app_kit::NSView>())
            }
            .expect("the handle names a view");
            let window = flui_view.window().expect("the FLUI view is in its window");
            Self { window, flui_view }
        }

        fn content_view(&self) -> objc2::rc::Retained<objc2_app_kit::NSView> {
            self.window
                .contentView()
                .expect("the window has a content view")
        }

        fn content_is(&self, class: &objc2::runtime::AnyClass) -> bool {
            use objc2::runtime::NSObjectProtocol as _;

            self.content_view().isKindOfClass(class)
        }

        /// What lies under everything else in the window's content view.
        fn lowest(&self) -> objc2::rc::Retained<objc2_app_kit::NSView> {
            let views = self.content_view().subviews();
            views.firstObject().expect("the content view holds FLUI's")
        }

        /// Whether `view` is the FLUI view.
        fn is_flui_view(&self, view: &objc2_app_kit::NSView) -> bool {
            same_view(view, &self.flui_view)
        }

        #[expect(
            unsafe_code,
            reason = "`-[NSView superview]`, which objc2-app-kit marks unsafe"
        )]
        fn flui_view_superview(&self) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
            // SAFETY: the FLUI view is alive (this tree retains it) and in its
            // window's view hierarchy, which nothing changes while the read
            // runs on the main thread the cases run on.
            unsafe { self.flui_view.superview() }
        }

        fn flui_view_is_first_responder(&self) -> bool {
            self.window.firstResponder().is_some_and(|responder| {
                std::ptr::addr_eq(
                    objc2::rc::Retained::as_ptr(&responder),
                    objc2::rc::Retained::as_ptr(&self.flui_view),
                )
            })
        }
    }

    /// The style and content view of an `NSGlassEffectView`, which
    /// `objc2-app-kit` binds only behind a feature this crate leaves off.
    #[cfg(target_os = "macos")]
    #[expect(
        unsafe_code,
        reason = "NSGlassEffectView's properties, sent by hand on a view of that class"
    )]
    fn glass_style_and_content(
        glass: &objc2_app_kit::NSView,
    ) -> (isize, Option<objc2::rc::Retained<objc2_app_kit::NSView>>) {
        // SAFETY: the caller checked that `glass` is an `NSGlassEffectView`,
        // whose `style` is an `NSInteger` property and `contentView` an
        // `NSView` one; read on the main thread the cases run on.
        unsafe {
            (
                objc2::msg_send![glass, style],
                objc2::msg_send![glass, contentView],
            )
        }
    }

    /// A material goes behind an AppKit window's content: an
    /// `NSVisualEffectView` comes under FLUI's view in the content view, and
    /// FLUI's stays where it is, still the first responder; setting another
    /// material changes the effect view in place; Liquid Glass replaces it
    /// with an `NSGlassEffectView` around the content view where AppKit has
    /// one and answers `NotOnThisDevice` where it has not; clearing leaves
    /// FLUI's view alone in the content view it had at first.
    #[cfg(target_os = "macos")]
    fn an_appkit_backdrop_goes_behind_the_content_and_comes_away() {
        use flui_native::os::macos::{
            GlassStyle, LiquidGlass, MacOSBackdrop, MacOSBackdropError, MacOSMaterial,
            MacOSWindowExt,
        };
        use flui_platform::{Unsupported, UnsupportedReason};
        use objc2::runtime::AnyClass;
        use objc2_app_kit::{NSVisualEffectMaterial, NSVisualEffectView};

        let platform: Box<dyn Platform> =
            Box::new(flui_native::MacOSPlatform::try_new().expect("the AppKit platform"));
        let window = platform
            .open_window(
                hidden(),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("an AppKit window opens");
        let appkit = window.appkit().expect("an AppKit window has its view");
        let tree = AppKitTree::of(window.as_ref());
        let root = tree.content_view();
        assert!(tree.is_flui_view(&tree.lowest()));

        let material = |tree: &AppKitTree| {
            tree.lowest()
                .downcast::<NSVisualEffectView>()
                .expect("an NSVisualEffectView is under FLUI's view")
                .material()
        };
        assert_eq!(
            appkit.set_backdrop(MacOSBackdrop::Material(MacOSMaterial::Sidebar)),
            Ok(())
        );
        let effect = tree.lowest();
        assert!(same_view(&tree.content_view(), &root));
        assert!(
            tree.flui_view_superview()
                .is_some_and(|superview| same_view(&superview, &root)),
            "FLUI's view stays where it was"
        );
        assert!(tree.flui_view_is_first_responder());
        assert_eq!(material(&tree), NSVisualEffectMaterial::Sidebar);

        assert_eq!(
            appkit.set_backdrop(MacOSBackdrop::Material(MacOSMaterial::HudWindow)),
            Ok(())
        );
        assert!(
            same_view(&tree.lowest(), &effect),
            "the effect view changes in place"
        );
        assert_eq!(material(&tree), NSVisualEffectMaterial::HUDWindow);

        let glass = MacOSBackdrop::Glass(LiquidGlass::default().with_style(GlassStyle::Clear));
        if let Some(glass_class) = AnyClass::get(c"NSGlassEffectView") {
            assert_eq!(appkit.set_backdrop(glass), Ok(()));
            assert!(tree.content_is(glass_class));
            let (style, content) = glass_style_and_content(&tree.content_view());
            assert_eq!(style, 1, "NSGlassEffectViewStyleClear");
            assert!(content.is_some_and(|content| same_view(&content, &root)));
            assert_eq!(root.subviews().count(), 1, "the material is gone");
            assert!(tree.flui_view_is_first_responder());
        } else {
            assert_eq!(
                appkit.set_backdrop(glass),
                Err(MacOSBackdropError::Unsupported(Unsupported::new(
                    UnsupportedReason::NotOnThisDevice
                )))
            );
            assert!(
                same_view(&tree.lowest(), &effect),
                "a refusal changes nothing"
            );
        }
        assert_eq!(
            appkit.set_backdrop(MacOSBackdrop::Glass(
                LiquidGlass::default().with_corner_radius(f64::NAN)
            )),
            Err(MacOSBackdropError::InvalidCornerRadius)
        );

        assert_eq!(appkit.clear_backdrop(), Ok(()));
        assert!(same_view(&tree.content_view(), &root));
        assert!(tree.is_flui_view(&tree.lowest()));
        assert!(tree.flui_view_is_first_responder());
        assert_eq!(appkit.clear_backdrop(), Ok(()), "nothing to take away");
        window.close_now();

        let window = platform
            .open_window(
                hidden().material(flui_platform::WindowMaterial::System),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("an AppKit window opens");
        assert!(window.state().backdrop, "it opens on the material it asked");
        assert_eq!(
            material(&AppKitTree::of(window.as_ref())),
            NSVisualEffectMaterial::WindowBackground
        );
        window.close_now();
    }

    /// Each `AppKitWindow` command reaches AppKit, read back from the
    /// `NSWindow`, and answers that the window is closed once it is. An alpha
    /// given while the window waits for its first frame is the alpha it is
    /// revealed at, not 1, and a collection behavior keeps the full-screen
    /// behavior the contract's mode needs.
    #[cfg(target_os = "macos")]
    fn appkit_window_commands_do_what_they_say_or_answer_closed() {
        use flui_native::os::macos::{
            AppKitWindowError, MacOSCollectionBehavior, MacOSSpaces, MacOSWindowAlpha,
            MacOSWindowExt, MacOSWindowLevel,
        };
        use flui_platform::{Unsupported, UnsupportedReason, WindowReveal};
        use objc2_app_kit::NSWindowCollectionBehavior;

        let platform: Box<dyn Platform> =
            Box::new(flui_native::MacOSPlatform::try_new().expect("the AppKit platform"));
        let window = platform
            .open_window(
                WindowOptions::default()
                    .title("os extensions")
                    .reveal(WindowReveal::AfterFirstFrame),
                flui_testing::window_handler::RecordingWindowHandler::new(),
            )
            .expect("an AppKit window opens");
        let appkit = window.appkit().expect("an AppKit window has its view");
        let tree = AppKitTree::of(window.as_ref());

        let half = MacOSWindowAlpha::try_new(0.5).expect("0.5 is an alpha");
        assert_eq!(appkit.set_alpha(half), Ok(()));
        assert!(
            tree.window.alphaValue().abs() < f64::EPSILON,
            "transparent until its first frame"
        );
        window.reveal_after_first_frame();
        assert!(
            (tree.window.alphaValue() - 0.5).abs() < f64::EPSILON,
            "revealed at the application's alpha"
        );
        assert_eq!(appkit.alpha(), Ok(half));

        assert_eq!(appkit.set_window_level(MacOSWindowLevel::Floating), Ok(()));
        assert_eq!(appkit.window_level(), Ok(MacOSWindowLevel::Floating));
        assert_eq!(
            appkit.set_collection_behavior(
                MacOSCollectionBehavior::default().spaces(MacOSSpaces::All)
            ),
            Ok(())
        );
        assert!(tree.window.collectionBehavior().contains(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenPrimary
        ));
        assert_eq!(appkit.set_has_shadow(false), Ok(()));
        assert!(!tree.window.hasShadow());

        window.close_now();
        let closed = Err(AppKitWindowError::Unsupported(Unsupported::new(
            UnsupportedReason::NoWindow,
        )));
        assert_eq!(appkit.set_has_shadow(true), closed);
        assert_eq!(appkit.set_alpha(MacOSWindowAlpha::OPAQUE), closed);
        assert_eq!(appkit.set_window_level(MacOSWindowLevel::Normal), closed);
        assert_eq!(
            appkit.window_level(),
            closed.map(|()| MacOSWindowLevel::Normal)
        );
        assert_eq!(appkit.enable_tabbing(), closed);
        assert_eq!(
            appkit.set_collection_behavior(MacOSCollectionBehavior::default()),
            closed
        );
        assert!(
            !tree.window.hasShadow(),
            "a closed window is left as it was"
        );
    }
}
