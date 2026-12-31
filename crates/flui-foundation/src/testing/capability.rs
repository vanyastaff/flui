//! What a test needs from the machine it runs on: a display server, a program, a device.
//!
//! A machine without it is no defect of the code, so the test ends early there. On GitHub Actions
//! the same early end is a check that quietly stopped running, so there the test fails, unless the
//! job says that it has no such thing:
//!
//! ```yaml
//! env:
//!   FLUI_LACKS: x11, dbus-daemon
//! ```
//!
//! For FLUI's own tests: another project's workflow sets the same `GITHUB_ACTIONS`.

use std::fmt::Display;
use std::process::{Command, Stdio};

/// The variable in which a job names what it lacks, separated by commas.
const LACKS: &str = "FLUI_LACKS";

/// Declares each capability with its name once, so that none is left out of `ALL`. `program` stands
/// before a name that starts one.
macro_rules! capabilities {
    ($($(#[$doc:meta])+ $variant:ident = $($program:ident)? $name:literal,)+) => {
        /// Something a machine may lack.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[non_exhaustive]
        pub enum Capability {
            $($(#[$doc])+ #[doc = concat!("\n\nNamed `", $name, "`.")] $variant,)+
        }

        impl Capability {
            /// Every capability a job may name.
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            /// The name a job gives it in `FLUI_LACKS`; of a program, the one it is started by.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name),+
                }
            }

            /// Whether its name is that of a program.
            const fn is_a_program(self) -> bool {
                match self {
                    $(Self::$variant => {
                        const PROGRAM: &[&str] = &[$(stringify!($program))?];
                        !PROGRAM.is_empty()
                    })+
                }
            }
        }
    };
}

capabilities! {
    /// An adapter that draws, with a device on it: a software one counts.
    Gpu = "gpu",
    /// The X server `DISPLAY` names, bare as `xvfb-run` starts it, with no window manager and no
    /// settings manager on it.
    X11 = "x11",
    /// The program, for an X server of the test's own.
    Xvfb = program "Xvfb",
    /// The program, a window manager for the test's own X server.
    Openbox = program "openbox",
    /// The program, for a bus of the test's own.
    DbusDaemon = program "dbus-daemon",
    /// The programs of the accessibility bus: `at-spi-bus-launcher`, and `dbus-send` to ask it.
    AtSpi = "at-spi",
    /// The library `libxkbcommon`.
    Xkbcommon = "xkbcommon",
    /// The library `libxkbcommon-x11`, which reads an X server's keymap.
    XkbcommonX11 = "xkbcommon-x11",
    /// The program, for a Wayland compositor of the test's own.
    Weston = program "weston",
    /// The program, for a Wayland compositor of the test's own with the protocols Weston lacks.
    Sway = program "sway",
    /// The compositor `WAYLAND_DISPLAY` names.
    Wayland = "wayland",
    /// A second output of that compositor.
    WaylandTwoOutputs = "wayland-two-outputs",
    /// A seat, without which that compositor activates no window.
    WaylandSeat = "wayland-seat",
    /// That compositor's `xdg_activation_v1`.
    WaylandActivation = "wayland-xdg-activation",
    /// That compositor's `zxdg_decoration_manager_v1`.
    WaylandDecoration = "wayland-xdg-decoration",
    /// That compositor's `wp_fractional_scale_manager_v1`.
    WaylandFractionalScale = "wayland-fractional-scale",
    /// That compositor's `zxdg_exporter_v2`.
    WaylandForeign = "wayland-xdg-foreign",
    /// That compositor's `zwlr_foreign_toplevel_manager_v1`, through which another client reads a
    /// window's app id.
    WaylandForeignToplevel = "wayland-foreign-toplevel",
    /// That compositor's `xdg_toplevel_icon_manager_v1`.
    WaylandToplevelIcon = "wayland-toplevel-icon",
    /// A maximized window, which a tiling compositor has none of.
    WaylandMaximize = "wayland-maximize",
    /// The Windows desktop that takes the user's input and that the screen shows; nextest starts a
    /// test on another one (ADR-0355).
    InputDesktop = "input-desktop",
    /// On macOS, a second application that takes the front from the test's.
    AppkitFront = "appkit-front",
    /// On macOS, the privacy permissions a test of the driver asks for: Accessibility, Input
    /// Monitoring, Screen Recording.
    MacosPermissions = "macos-permissions",
    /// On macOS, the window server's picture of a window.
    WindowPicture = "window-picture",
    /// Google Chrome, or Chromium where a test takes it as well.
    Chrome = "chrome",
    /// Mozilla Firefox.
    Firefox = "firefox",
    /// The web build of the driver's scenario app, which `FLUI_WEB_INPUT_BUNDLE` names.
    WebBuild = "web-build",
    /// The screen reader Orca, with none of the user's running.
    Orca = program "orca",
    /// The input method IBus.
    Ibus = program "ibus-daemon",
    /// The input method Fcitx5.
    Fcitx5 = program "fcitx5",
    /// The screen reader NVDA, a portable copy of which `FLUI_NVDA` names.
    Nvda = "nvda",
    /// The Android device and the scenario apps that the variables `FLUI_ANDROID_*` name.
    Android = "android",
    /// The iOS Simulator and the scenario app that the variables `FLUI_IOS_*` name.
    IosSimulator = "ios-simulator",
}

impl Capability {
    /// Passes on what the test found of this capability. `None` tells the test to end: the machine
    /// lacks it and may, which the test's output says.
    ///
    /// A capability a job names and has all the same is used.
    ///
    /// # Panics
    ///
    /// On GitHub Actions, where nothing was found and the job does not name the capability in
    /// `FLUI_LACKS`; and anywhere, where the variable holds a name that is none of [`Self::ALL`].
    #[track_caller]
    #[must_use = "`None` tells the test to end"]
    pub fn offered<T>(self, found: Option<T>) -> Option<T> {
        self.tried(found.ok_or("the test found none"))
    }

    /// [`Self::offered`] for an attempt that says why it failed, which the output repeats.
    ///
    /// # Panics
    ///
    /// As [`Self::offered`].
    #[track_caller]
    #[must_use = "`None` tells the test to end"]
    pub fn tried<T>(self, attempt: Result<T, impl Display>) -> Option<T> {
        // Read where nothing is missing too, so that a misspelt name fails the job at once.
        let _ = self.is_named_lacking();
        match attempt {
            Ok(found) => Some(found),
            Err(why) => {
                self.missing(why);
                None
            }
        }
    }

    /// Says that the machine lacks this capability: `why`, and what of the test runs without it.
    ///
    /// # Panics
    ///
    /// As [`Self::offered`].
    #[track_caller]
    pub fn missing(self, why: impl Display) {
        let on_actions = std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true");
        assert!(
            self.is_named_lacking() || !on_actions,
            "this job has no {name} and does not say so: provide it, or add `{name}` to {LACKS} \
             ({why})",
            name = self.name()
        );
        #[expect(
            clippy::print_stderr,
            reason = "the output of the test says what it skipped"
        )]
        {
            eprintln!("skipped: no {} ({why})", self.name());
        }
    }

    /// Whether the program this capability is named after starts here, asked for its help; where it
    /// does not, the test ends as [`Self::offered`] says.
    ///
    /// # Panics
    ///
    /// As [`Self::offered`]; and anywhere, for a capability that is no program.
    #[track_caller]
    #[must_use = "`false` tells the test to end"]
    pub fn starts(self) -> bool {
        assert!(
            self.is_a_program(),
            "BUG: `{}` is no program to start",
            self.name()
        );
        let started = Command::new(self.name())
            .arg("--help")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        self.tried(started).is_some()
    }

    #[track_caller]
    fn is_named_lacking(self) -> bool {
        let lacks = match std::env::var(LACKS) {
            Ok(lacks) => lacks,
            Err(std::env::VarError::NotPresent) => return false,
            Err(error) => panic!("{LACKS}: {error}"),
        };
        let mut named = false;
        for name in lacks
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let known = Self::ALL.iter().find(|known| known.name() == name);
            let known = known.unwrap_or_else(|| panic!("{LACKS} names `{name}`, no capability"));
            named |= *known == self;
        }
        named
    }
}
