//! The Win32 window, in its halves (ADR-0151 §10):
//!
//! - [`limits`] and [`mode`]: the pure half, compiled and tested on every
//!   host: the size limits the system asks for and the mode the window
//!   tracks with what its way back needs, as rules over plain values;
//! - [`chrome`]: the pure half too: what `WM_NCCALCSIZE` leaves of the frame
//!   of a window whose application draws its title bar, the auto-hide app bar
//!   a maximized one leaves its edge, and what `WM_NCHITTEST` answers from its
//!   chrome regions (ADR-0286);
//! - `rescale`: the pure half too: the outer size that keeps a window's
//!   content at its logical size when its DPI changes;
//! - `resize_step`: the pure half too: which size a drag is about to give the
//!   window, and when a frame of that size may be shown;
//! - `record`: the pure half too: what the window procedure records of a
//!   window, which its wrappers and its context share without a lock;
//! - `standing`: the pure half too: where the window stands in the desktop's
//!   input, from what its messages tell of its thread's and which window is in
//!   front;
//! - `app_bars`: the auto-hide app bars the shell answers for a monitor, which
//!   a maximized window without the system's title bar leaves their edge;
//! - [`material`]: the pure half too: from which build the window draws a
//!   material behind it;
//! - [`sizing`]: the pure half too: the steps and the proportion a window
//!   keeps while the user drags its frame, which Win32 has neither of;
//! - `cursor`: the cursor the window shows and how it holds the pointer;
//! - `icon`: the icon the window shows, and the one it shows without the
//!   application's; `pixel_icon`: an icon or a cursor made of pixels, which
//!   `icon` and `cursor` own;
//! - `attention`: how it points the user at itself, and `capture`: whether
//!   other programs see it in what they read of the screen;
//! - `holds`: the window context's grab and `WM_SIZING` handling, over
//!   `cursor` and `sizing`;
//! - `window`: [`WindowsWindow`], the handle a host hands out, how it opens
//!   and what its commands ask of the OS;
//! - `set`: [`WindowSet`], the windows of a platform, which the loop holds as
//!   `owner::windows::ClassWindows`, the window position and where a window
//!   opens;
//! - `proc`: the window's context in its `GWLP_USERDATA` slot and the
//!   window's own messages, the hook `WindowProc` the host registers on FLUI's
//!   window class;
//! - `dpi`: what the window does as its DPI changes;
//! - `fullscreen`: how it enters and leaves fullscreen;
//! - `visibility`: what hides it from the screen while it is shown;
//! - `frames`: when a window's frame is asked for and when it starts;
//! - `live_resize`: how a step of the user's drag draws its size;
//! - `popups`: its popups, each in an owned window of its own (ADR-0536);
//! - `layers`: the `DirectComposition` tree that shows the renderer's swap
//!   chains in the window, one at a time (ADR-0500);
//! - `close`: how a window ends, its retirement and the destruction or keep
//!   of the native window after its handler let go;
//! - `cloak`: the owner thread's one subscription to cloak changes, the hook
//!   `CloakWatch` the host registers beside it;
//! - `backdrop`: what the desktop window manager draws around and behind the
//!   window, and the extension trait that sets it.

// The halves under `cfg(windows)` are one of the workspace's sanctioned
// `unsafe` FFI islands — direct Win32 calls have no safe wrapper. The
// workspace lint `unsafe_code = "warn"` is opted out here, at the module
// boundary, rather than for the whole crate (see `lib.rs`); every `unsafe`
// block still carries its own `// SAFETY:` comment stating the invariant
// that makes it sound. The pure half forbids it.
#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "the window is created and driven through Win32 FFI"
    )
)]

#[cfg(windows)]
mod app_bars;
#[cfg(windows)]
mod app_id;
#[cfg(windows)]
mod attention;
#[cfg(windows)]
pub(crate) mod backdrop;
#[cfg(windows)]
mod backing;
#[cfg(windows)]
mod capture;
pub(crate) mod chrome;
#[cfg(windows)]
mod cloak;
#[cfg(windows)]
mod close;
#[cfg(any(windows, test))]
mod compositor_boost;
#[cfg(windows)]
mod cursor;
#[cfg(windows)]
mod dpi;
pub(crate) mod frame_timing;
#[cfg(windows)]
mod frames;
#[cfg(windows)]
mod fullscreen;
#[cfg(windows)]
mod geometry;
#[cfg(windows)]
mod ground;
#[cfg(windows)]
mod holds;
#[cfg(windows)]
pub(crate) mod icon;
#[cfg(windows)]
mod layers;
pub(crate) mod limits;
#[cfg(windows)]
mod live_resize;
#[cfg(windows)]
mod native_views;
#[cfg(any(windows, test))]
pub(crate) mod occlusion;
#[cfg(windows)]
mod pixel_icon;
#[cfg(windows)]
pub(crate) mod popups;
#[cfg(windows)]
pub(crate) mod proc;
#[cfg(any(windows, test))]
mod record;
#[cfg(any(windows, test))]
mod rescale;
#[cfg(any(windows, test))]
mod resize_step;
#[cfg(windows)]
mod screen;
#[cfg(windows)]
mod sent_messages;
#[cfg(windows)]
mod set;
#[cfg(any(windows, test))]
mod show_requests;
pub(crate) mod sizing;
#[cfg(any(windows, test))]
mod standing;
#[cfg(windows)]
mod visibility;
#[cfg(windows)]
mod window;

#[cfg(all(test, target_os = "windows"))]
mod app_bar_tests;
#[cfg(all(test, target_os = "windows"))]
mod delivery_tests;
#[cfg(all(test, target_os = "windows"))]
mod frame_tests;
#[cfg(all(test, target_os = "windows"))]
mod geometry_tests;

#[cfg(windows)]
pub(crate) use cloak::CloakWatch;
#[cfg(windows)]
pub(crate) use occlusion::OcclusionWatch;
#[cfg(windows)]
pub(crate) use set::WindowSet;
#[cfg(windows)]
pub(crate) use window::WindowsWindow;

pub(crate) mod mode {
    //! How a Win32 window occupies its monitor. Win32 reports a window's
    //! minimized and maximized states (`WM_SIZE`), but fullscreen is FLUI's own
    //! toggle: a borderless window over its monitor, which keeps the rectangle
    //! it returns to.

    #![forbid(unsafe_code)]
    // Elsewhere than on Windows this module is compiled for its tests alone,
    // which reach the mode's flags and not every transition the window
    // procedure makes.
    #![cfg_attr(
        not(windows),
        allow(
            dead_code,
            reason = "off Windows the mode is compiled for its tests, which do not reach every transition"
        )
    )]

    use flui_foundation::geometry::Bounds;

    use crate::window::state::ModeFlags;

    /// How the window occupies its monitor, with what the way back needs: the
    /// native tracking behind the public `WindowMode`, which
    /// `window::state::mode_of` decides from its [`flags`](Self::flags).
    #[derive(Debug, Clone, Copy, Default)]
    pub(crate) enum NativeMode {
        #[default]
        Normal,
        /// Iconified. A fullscreen window that was minimized keeps the
        /// rectangle it returns to, so restoring it brings fullscreen back.
        Minimized {
            from_fullscreen: Option<Bounds<i32>>,
        },
        /// Maximized.
        Maximized,
        /// Borderless over the whole monitor; `restore_bounds` is the outer
        /// rectangle in device pixels the window returns to.
        Fullscreen { restore_bounds: Bounds<i32> },
    }

    impl NativeMode {
        pub(crate) fn is_fullscreen(&self) -> bool {
            matches!(self, Self::Fullscreen { .. })
        }

        /// The rectangle a fullscreen window returns to, also while it is
        /// minimized (a minimized fullscreen window is still the fullscreen
        /// window it comes back as); `None` for every other mode.
        pub(crate) fn fullscreen_bounds(&self) -> Option<Bounds<i32>> {
            match *self {
                Self::Fullscreen { restore_bounds }
                | Self::Minimized {
                    from_fullscreen: Some(restore_bounds),
                } => Some(restore_bounds),
                _ => None,
            }
        }

        /// Whether this is fullscreen, or minimized out of fullscreen.
        pub(crate) fn holds_fullscreen(&self) -> bool {
            self.fullscreen_bounds().is_some()
        }

        /// The same mode with the rectangle a fullscreen window returns to
        /// replaced; any other mode is returned as it is.
        pub(crate) fn with_fullscreen_bounds(self, bounds: Bounds<i32>) -> Self {
            match self {
                Self::Fullscreen { .. } => Self::Fullscreen {
                    restore_bounds: bounds,
                },
                Self::Minimized {
                    from_fullscreen: Some(_),
                } => Self::Minimized {
                    from_fullscreen: Some(bounds),
                },
                other => other,
            }
        }

        pub(crate) fn is_minimized(&self) -> bool {
            matches!(self, Self::Minimized { .. })
        }

        pub(crate) fn is_maximized(&self) -> bool {
            matches!(self, Self::Maximized)
        }

        pub(crate) fn is_normal(&self) -> bool {
            matches!(self, Self::Normal)
        }

        /// Every transition is allowed except to the same mode.
        pub(crate) fn can_transition_to(&self, next: &Self) -> bool {
            std::mem::discriminant(self) != std::mem::discriminant(next)
        }

        /// What this mode says of the window. The mode is one enum, but a
        /// fullscreen window that was minimized holds two facts, minimized
        /// and fullscreen, and which one wins is the one precedence
        /// `window::state::mode_of` keeps for every window system; mapping the
        /// enum straight to a `WindowMode` would state that precedence a
        /// second time.
        pub(crate) fn flags(&self) -> ModeFlags {
            ModeFlags {
                minimized: self.is_minimized(),
                fullscreen: self.holds_fullscreen(),
                maximized: self.is_maximized(),
            }
        }
    }

    /// `rect` moved, and shrunk on a side where it is larger, so that it lies
    /// inside `area`: where a window comes back to when the monitor it left
    /// is gone, fitted to the work area of the nearest monitor that is there.
    /// A rectangle already inside `area` is returned as it is. Computed in
    /// `i64`, so no sum of two coordinates overflows.
    pub(crate) fn fit_within(rect: Bounds<i32>, area: Bounds<i32>) -> Bounds<i32> {
        let fit = |origin: i32, extent: i32, start: i32, room: i32| -> (i32, i32) {
            let room = i64::from(room.max(0));
            let extent = i64::from(extent.max(0)).min(room);
            let start = i64::from(start);
            let origin = i64::from(origin).clamp(start, start + room - extent);
            // Both lie inside `area`'s own `i32` span.
            (
                i32::try_from(origin).expect("BUG: a coordinate inside the area fits i32"),
                i32::try_from(extent).expect("BUG: an extent within the area fits i32"),
            )
        };
        let (x, width) = fit(
            rect.origin.x,
            rect.size.width,
            area.origin.x,
            area.size.width,
        );
        let (y, height) = fit(
            rect.origin.y,
            rect.size.height,
            area.origin.y,
            area.size.height,
        );
        Bounds {
            origin: flui_foundation::geometry::Point::new(x, y),
            size: flui_foundation::geometry::Size::new(width, height),
        }
    }

    #[cfg(test)]
    mod tests {
        use flui_foundation::geometry::{Bounds, Point, Size};

        use super::fit_within;

        fn rect(x: i32, y: i32, width: i32, height: i32) -> Bounds<i32> {
            Bounds {
                origin: Point::new(x, y),
                size: Size::new(width, height),
            }
        }

        #[test]
        fn a_rectangle_comes_back_inside_a_monitor_that_is_there() {
            let work = rect(0, 0, 1920, 1040);
            let cases = [
                (
                    "inside stays",
                    rect(100, 80, 800, 600),
                    rect(100, 80, 800, 600),
                ),
                (
                    "on a monitor to the right that is gone",
                    rect(2200, 100, 800, 600),
                    rect(1120, 100, 800, 600),
                ),
                (
                    "on a monitor to the left that is gone",
                    rect(-1500, -200, 800, 600),
                    rect(0, 0, 800, 600),
                ),
                (
                    "larger than the work area",
                    rect(-10, -10, 2560, 1440),
                    rect(0, 0, 1920, 1040),
                ),
                (
                    "at the edge of the coordinate range",
                    rect(i32::MAX - 10, i32::MIN, 800, 600),
                    rect(1120, 0, 800, 600),
                ),
            ];
            for (name, from, wanted) in cases {
                assert_eq!(fit_within(from, work), wanted, "{name}");
            }
            let offset = rect(-1280, 40, 1280, 984);
            assert_eq!(
                fit_within(rect(5000, 5000, 640, 480), offset),
                rect(-640, 544, 640, 480),
                "a work area left of the primary and below a top taskbar"
            );
        }
    }
}

pub(crate) mod material {
    //! Which Windows builds draw a material behind a window: the one gate the
    //! window's [`WindowCapabilities::material`](flui_platform::WindowCapabilities::material),
    //! the `SetMaterial` command and `Win32Window::set_backdrop` all take, so
    //! none of them can disagree with another.

    #![forbid(unsafe_code)]

    use flui_platform::{
        Unsupported, UnsupportedReason, WindowCapabilities, WindowCommand, WindowMaterial,
    };

    use crate::version::gate::windows::WindowsBuild;
    use crate::version::gate::{Gate, Since};

    /// `DWMWA_SYSTEMBACKDROP_TYPE`, the desktop window manager attribute that
    /// draws a system material behind a window, from Windows 11 22H2 (build
    /// 22621). Without it a window draws no material: its capability is
    /// `Unavailable` on this device, and admission refuses `SetMaterial` with
    /// `NotOnThisDevice`.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct SystemBackdrop;

    impl Gate for SystemBackdrop {
        type Version = WindowsBuild;
        const SINCE: u64 = 22621;
    }

    /// What windows draw materials with on `build`: the proof it has the
    /// attribute, or why not.
    pub(crate) fn gate(build: WindowsBuild) -> Result<Since<SystemBackdrop>, Unsupported> {
        build
            .since::<SystemBackdrop>()
            .ok_or(Unsupported::new(UnsupportedReason::NotOnThisDevice))
    }

    /// `capabilities` as a window on a build that passed or failed the
    /// [`gate`] has them: below it the material is `Unavailable` on this
    /// device.
    pub(crate) const fn below_the_gate(
        capabilities: WindowCapabilities,
        gate: &Result<Since<SystemBackdrop>, Unsupported>,
    ) -> WindowCapabilities {
        match gate {
            Ok(_) => capabilities,
            Err(_) => capabilities.unavailable(
                &WindowCommand::SetMaterial(WindowMaterial::Opaque),
                flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE,
            ),
        }
    }

    #[cfg(test)]
    mod tests {
        use flui_platform::{
            AdmissionError, Availability, UnsupportedReason, WindowCapabilities, WindowCommand,
            WindowMaterial,
        };

        use super::{SystemBackdrop, below_the_gate, gate};
        use crate::version::gate::testing::row;
        use crate::version::gate::windows::WindowsBuild;
        use crate::window::capabilities::CapabilityReading as _;

        /// One row per build around the gate: below it a window has no
        /// material and admission refuses one with `NotOnThisDevice`; from it
        /// on, the material is admitted.
        #[test]
        fn system_backdrop_gate_table() {
            let mut failures = row::<SystemBackdrop>(
                "SystemBackdrop",
                WindowsBuild::from_number(22620),
                WindowsBuild::from_number(22621),
                WindowsBuild::UNKNOWN,
            );
            let cases = [
                (WindowsBuild::from_number(19045), Availability::Unavailable),
                (WindowsBuild::from_number(22000), Availability::Unavailable),
                (WindowsBuild::from_number(22620), Availability::Unavailable),
                (WindowsBuild::UNKNOWN, Availability::Unavailable),
                (WindowsBuild::from_number(22621), Availability::Native),
                (WindowsBuild::from_number(26100), Availability::Native),
            ];
            for (build, wanted) in cases {
                let capabilities = below_the_gate(WindowCapabilities::ALL, &gate(build));
                let admission = WindowCommand::SetMaterial(WindowMaterial::System).admit(
                    &capabilities
                        .publish()
                        .expect("the process has publications left"),
                );
                let answer_holds = match (&admission, wanted) {
                    (Ok(_), Availability::Native) => true,
                    (Err(AdmissionError::Unsupported(refused)), Availability::Unavailable) => {
                        refused.reason == UnsupportedReason::NotOnThisDevice
                    }
                    _ => false,
                };
                if capabilities.material().availability() != wanted || !answer_holds {
                    failures.push(format!(
                        "{build}: material {:?}, admission {admission:?}, wanted {wanted:?}",
                        capabilities.material()
                    ));
                }
            }
            assert!(failures.is_empty(), "{failures:#?}");
        }
    }
}
