//! What the AppKit and UIKit windows report and are asked, as pure rules:
//! where an `NSWindow` is (`frame`), which mode it is in and how to reach
//! another (`mode`), how a frame styles it and where its traffic lights go
//! (`title_bar`), where its popups (`popup`) and native views (`native_view`) are, whether its
//! surface is seen (`surface`), and which screen edges a UIKit window defers its system gestures
//! on (`screen_edges`).
//!
//! Nothing here calls the OS, so `test` keeps the rules checked on every host.

#![forbid(unsafe_code)]

#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) mod native_view;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod popup;

#[cfg(any(target_os = "macos", test))]
pub(crate) mod frame {
    //! Where an `NSWindow` is, in the terms of the window contract.
    //!
    //! AppKit measures from the bottom-left corner of the primary screen, in
    //! points; this module flips that into points from the primary screen's
    //! top-left corner, AppKit's desktop seen from the top. The contract
    //! measures a window's outer top-left on a display, in that display's
    //! logical pixels from its corner (ADR-0364): on macOS a screen's logical
    //! pixels are points, and a screen publishes its corner in that flipped
    //! desktop ([`DisplayDescription::origin`]), so a position on it is the desktop
    //! point less the corner, with no scale between them.

    use flui_foundation::geometry::{Bounds, EdgeInsets, Point, Size};
    use flui_platform::{DisplayDescription, SizeConstraints, WindowExtent, WindowPosition};

    use crate::version::gate::{Gate, apple::MacOSVersion};

    /// Any content limit at or beyond this counts as AppKit's "no limit"
    /// (`contentMaxSize` defaults to `CGFLOAT_MAX`, or `FLT_MAX` on older systems).
    const UNLIMITED_FROM: f64 = 1.0e30;

    /// `NSScreen.safeAreaInsets` (macOS 12): the bands of a screen its camera
    /// housing takes. Before it a screen reports none, and a window has no
    /// safe area.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct ScreenSafeArea;

    impl Gate for ScreenSafeArea {
        type Version = MacOSVersion;
        const SINCE: u64 = MacOSVersion::new(12, 0, 0).rank();
    }

    /// The safe area of a window whose content AppKit reports at `content`,
    /// on the screen whose frame is `screen` and whose `safeAreaInsets` are
    /// `unsafe_edges`, both rectangles in AppKit's desktop: on each edge, how
    /// much of the content lies in that edge's unsafe band of the screen, in
    /// the content's logical pixels, which are points.
    ///
    /// A window that covers its screen, as a full-screen window does where
    /// the system does not keep it below the camera housing, has the
    /// screen's insets; one that lies clear of the bands, as a window under
    /// the menu bar does, has none. An inset is never more than its band:
    /// the part of a window past the screen's edge is on another screen or
    /// on none, and the housing covers none of it. Numbers that are not
    /// finite, a content or a screen with no area and a negative inset give
    /// no inset.
    pub(crate) fn safe_area_on_screen(
        content: Bounds<f64>,
        screen: Bounds<f64>,
        unsafe_edges: EdgeInsets,
    ) -> EdgeInsets {
        // AppKit measures up from the bottom; the bands are measured in from
        // each edge, so the content's sides are taken from the screen's
        // top-left corner.
        let top_of = |rect: Bounds<f64>| rect.origin.y + rect.size.height;
        let left = content.origin.x - screen.origin.x;
        let top = top_of(screen) - top_of(content);
        let (right, bottom) = (left + content.size.width, top + content.size.height);
        let (width, height) = (screen.size.width, screen.size.height);
        if ![left, top, right, bottom, width, height]
            .into_iter()
            .all(f64::is_finite)
            || right <= left
            || bottom <= top
            || width <= 0.0
            || height <= 0.0
        {
            return EdgeInsets::ZERO;
        }
        // The length the spans `from..to` and `band_from..band_to` share.
        let shared = |from: f64, to: f64, band_from: f64, band_to: f64| {
            (to.min(band_to) - from.max(band_from)).max(0.0)
        };
        // How far a band reaches in from its edge of a screen `side` long.
        let band = |inset: f64, side: f64| {
            if inset.is_finite() && inset > 0.0 {
                inset.min(side)
            } else {
                0.0
            }
        };
        // A band lies over the content only where the content is on the
        // screen along the band's edge.
        let reaches_across = shared(left, right, 0.0, width) > 0.0;
        let reaches_down = shared(top, bottom, 0.0, height) > 0.0;
        let covered = |on_screen: bool, length: f64| if on_screen { length } else { 0.0 };
        EdgeInsets::new(
            covered(
                reaches_across,
                shared(top, bottom, 0.0, band(unsafe_edges.top, height)),
            ),
            covered(
                reaches_down,
                shared(left, right, width - band(unsafe_edges.right, width), width),
            ),
            covered(
                reaches_across,
                shared(
                    top,
                    bottom,
                    height - band(unsafe_edges.bottom, height),
                    height,
                ),
            ),
            covered(
                reaches_down,
                shared(left, right, 0.0, band(unsafe_edges.left, width)),
            ),
        )
    }

    /// The outer top-left of a window whose frame AppKit reports as `frame`, as
    /// a point of AppKit's flipped desktop: points from the primary screen's
    /// top-left corner, which [`position_on`] turns into a position on a
    /// screen. `primary_height` is the height of the primary screen
    /// (`NSScreen.screens[0]`), whose bottom-left corner is AppKit's origin.
    ///
    /// `None` when a number is not finite: a position is never published from a
    /// value that could not be applied again.
    pub(crate) fn top_left_of_frame(frame: Bounds<f64>, primary_height: f64) -> Option<Point<f64>> {
        let top = primary_height - (frame.origin.y + frame.size.height);
        [frame.origin.x, top, frame.size.width, frame.size.height]
            .iter()
            .all(|number| number.is_finite())
            .then(|| Point::new(frame.origin.x, top))
    }

    /// The point `setFrameTopLeftPoint:` takes to put a window's outer top-left
    /// corner at `top_left`.
    pub(crate) fn cocoa_top_left_point(top_left: Point<f64>, primary_height: f64) -> Point<f64> {
        Point::new(top_left.x, primary_height - top_left.y)
    }

    /// Position `at`, whose display is `display`, as a point of AppKit's
    /// flipped desktop: the screen's corner plus `at`. `None` for a point past
    /// the finite numbers.
    pub(crate) fn desktop_point(
        at: WindowPosition,
        display: &DisplayDescription,
    ) -> Option<Point<f64>> {
        let corner = display.origin.get();
        let point = Point::new(
            f64::from(corner.x) + at.at().x,
            f64::from(corner.y) + at.at().y,
        );
        (point.x.is_finite() && point.y.is_finite()).then_some(point)
    }

    /// The point `desktop` of AppKit's flipped desktop as a position on
    /// `display`: the point less the screen's corner, which a window that
    /// hangs past its screen's edge, or spans two screens, may put outside
    /// the screen's extent.
    pub(crate) fn position_on(
        desktop: Point<f64>,
        display: &DisplayDescription,
    ) -> Option<WindowPosition> {
        let corner = display.origin.get();
        WindowPosition::try_new(
            display.id,
            Point::new(
                desktop.x - f64::from(corner.x),
                desktop.y - f64::from(corner.y),
            ),
        )
        .ok()
    }

    /// The inner-size limits a window reports through `contentMinSize` and
    /// `contentMaxSize`.
    ///
    /// AppKit's "no limit" is a zero minimum and a huge maximum. A limit on one
    /// axis only keeps the other axis at `f64::MAX`, which is what writing it back
    /// asks AppKit for, so the pair round-trips.
    pub(crate) fn constraints_of_content_limits(min: Size<f64>, max: Size<f64>) -> SizeConstraints {
        let floor = |value: f64| {
            if value.is_finite() {
                value.max(0.0)
            } else {
                0.0
            }
        };
        let ceiling = |value: f64| {
            if value.is_finite() && value < UNLIMITED_FROM {
                value
            } else {
                f64::MAX
            }
        };
        let min = Size::new(floor(min.width), floor(min.height));
        let max = Size::new(ceiling(max.width), ceiling(max.height));
        // Finite and not negative by `floor` and `ceiling`, so each is an
        // extent.
        let limit = |size: Size<f64>| WindowExtent::try_new(size).ok();
        SizeConstraints::new(
            (min.width > 0.0 || min.height > 0.0)
                .then(|| limit(min))
                .flatten(),
            (max.width < f64::MAX || max.height < f64::MAX)
                .then(|| limit(max))
                .flatten(),
        )
    }

    /// The `contentMinSize` and `contentMaxSize` that give a window `constraints`.
    pub(crate) fn content_limits_of_constraints(
        constraints: SizeConstraints,
    ) -> (Size<f64>, Size<f64>) {
        (
            constraints
                .min
                .map_or(Size::new(0.0, 0.0), WindowExtent::get),
            constraints
                .max
                .map_or(Size::new(f64::MAX, f64::MAX), WindowExtent::get),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const PRIMARY: f64 = 900.0;

        fn frame(x: f64, y: f64, width: f64, height: f64) -> Bounds<f64> {
            Bounds {
                origin: Point::new(x, y),
                size: Size::new(width, height),
            }
        }

        #[test]
        fn a_frame_becomes_an_outer_top_left() {
            // (what the frame is, its cocoa rectangle, the top-left it publishes)
            let rows = [
                (
                    "at rest on the primary screen",
                    frame(100.0, 300.0, 800.0, 500.0),
                    Some((100.0, 100.0)),
                ),
                (
                    "flush with the top of the primary screen",
                    frame(0.0, 400.0, 800.0, 500.0),
                    Some((0.0, 0.0)),
                ),
                (
                    "above the primary screen",
                    frame(0.0, 1000.0, 800.0, 500.0),
                    Some((0.0, -600.0)),
                ),
                (
                    "on a screen left of the primary",
                    frame(-1920.0, 200.0, 800.0, 500.0),
                    Some((-1920.0, 200.0)),
                ),
                (
                    "taller than the screen",
                    frame(0.0, -100.0, 800.0, 1200.0),
                    Some((0.0, -200.0)),
                ),
                (
                    "a position that is not a number",
                    frame(f64::NAN, 0.0, 800.0, 500.0),
                    None,
                ),
                (
                    "an infinite extent",
                    frame(0.0, 0.0, f64::INFINITY, 500.0),
                    None,
                ),
            ];
            for (name, input, expected) in rows {
                let published = top_left_of_frame(input, PRIMARY).map(|at| (at.x, at.y));
                assert_eq!(published, expected, "{name}");
            }
        }

        #[test]
        fn a_window_placed_at_a_published_top_left_publishes_it_again() {
            for (x, y) in [(0.0, 0.0), (100.0, 100.0), (-1920.0, 200.0), (50.0, -600.0)] {
                let top_left = Point::new(x, y);
                // The corner `setFrameTopLeftPoint:` moves the frame to.
                let corner = cocoa_top_left_point(top_left, PRIMARY);
                assert_eq!(
                    top_left_of_frame(frame(corner.x, corner.y - 500.0, 800.0, 500.0), PRIMARY),
                    Some(top_left),
                    "({x}, {y})"
                );
            }
        }

        /// A screen whose corner sits at `corner` in AppKit's flipped desktop,
        /// at `scale`.
        fn display(scale: f64, corner: (i32, i32)) -> DisplayDescription {
            use flui_platform::{
                DesktopOrigin, DisplayBounds, DisplayId, DisplayKey, DisplayRegistry,
            };

            let id: DisplayId = DisplayRegistry::new()
                .mint(&DisplayKey::MacosUuid([1; 16]))
                .expect("a fresh registry has ids");
            DisplayDescription::new(
                id,
                "test".to_string(),
                DesktopOrigin::new(corner.0, corner.1),
                DisplayBounds::whole(Size::new(1440.0, 900.0)).expect("a screen"),
                flui_foundation::geometry::DevicePixelRatio::try_new(scale)
                    .expect("a positive ratio"),
            )
        }

        /// A position is a point of its screen in points from its corner:
        /// AppKit's desktop point less the screen's corner, whatever the
        /// screen's scale, and back.
        #[test]
        fn a_position_on_a_display_becomes_a_global_one() {
            let at = Point::new(40.0, 30.0);
            // (name, screen, desktop point)
            let rows = [
                ("the primary at 2x", display(2.0, (0, 0)), (40.0, 30.0)),
                (
                    "a 1x screen right of a 1440-point primary",
                    display(1.0, (1440, 180)),
                    (1480.0, 210.0),
                ),
                (
                    "a 2x screen left of and above the primary",
                    display(2.0, (-1920, -1080)),
                    (-1880.0, -1050.0),
                ),
            ];
            for (name, screen, (x, y)) in rows {
                let position = WindowPosition::try_new(screen.id, at).expect("a point");
                let desktop = desktop_point(position, &screen).expect("a finite point");
                assert_eq!((desktop.x, desktop.y), (x, y), "{name}");
                assert_eq!(
                    position_on(desktop, &screen),
                    Some(position),
                    "{name}: back"
                );
            }
            let screen = display(1.0, (1440, 0));
            let far = WindowPosition::try_new(screen.id, Point::new(f64::MAX, 0.0))
                .expect("a finite point");
            assert_eq!(
                desktop_point(far, &screen),
                Some(Point::new(f64::MAX, 0.0)),
                "a corner plus the largest number rounds to it, and stays finite"
            );
        }

        #[test]
        fn content_limits_become_constraints_and_back() {
            let none = (Size::new(0.0, 0.0), Size::new(f64::MAX, f64::MAX));
            let default_max = Size::new(f64::from(f32::MAX), f64::from(f32::MAX));
            let limits = |min, max| SizeConstraints::try_new(min, max).expect("finite limits");
            // (name, appkit min, appkit max, constraints)
            let rows = [
                ("appkit's defaults", none.0, none.1, SizeConstraints::NONE),
                (
                    "the older FLT_MAX default",
                    none.0,
                    default_max,
                    SizeConstraints::NONE,
                ),
                (
                    "a minimum only",
                    Size::new(320.0, 240.0),
                    none.1,
                    limits(Some(Size::new(320.0, 240.0)), None),
                ),
                (
                    "a maximum only",
                    none.0,
                    Size::new(1600.0, 1200.0),
                    limits(None, Some(Size::new(1600.0, 1200.0))),
                ),
                (
                    "both",
                    Size::new(320.0, 240.0),
                    Size::new(1600.0, 1200.0),
                    limits(
                        Some(Size::new(320.0, 240.0)),
                        Some(Size::new(1600.0, 1200.0)),
                    ),
                ),
                (
                    "a limit on the width alone",
                    Size::new(0.0, 0.0),
                    Size::new(1600.0, f64::MAX),
                    limits(None, Some(Size::new(1600.0, f64::MAX))),
                ),
                (
                    "numbers that are not numbers mean no limit",
                    Size::new(f64::NAN, -5.0),
                    Size::new(f64::NAN, f64::INFINITY),
                    SizeConstraints::NONE,
                ),
            ];
            for (name, min, max, expected) in rows {
                let read = constraints_of_content_limits(min, max);
                assert_eq!(read, expected, "{name}");
                let (min, max) = content_limits_of_constraints(read);
                assert_eq!(
                    constraints_of_content_limits(min, max),
                    read,
                    "{name}: round trip"
                );
            }
        }

        /// Each row: the screen's frame, its `safeAreaInsets` (stand-ins for
        /// a panel with a camera housing), the window's content rectangle,
        /// and the safe area the window has.
        #[test]
        fn a_window_under_the_camera_housing_has_its_band_as_a_safe_area() {
            let panel = frame(0.0, 0.0, 1512.0, 982.0);
            let housing = EdgeInsets::new(32.0, 0.0, 0.0, 0.0);
            let top = |inset: f64| EdgeInsets::new(inset, 0.0, 0.0, 0.0);
            let beside = frame(-1512.0, 300.0, 1512.0, 982.0);
            let rows = [
                (
                    "a window that covers the screen has the screen's inset",
                    panel,
                    housing,
                    panel,
                    top(32.0),
                ),
                (
                    "a full-screen window the system keeps below the housing has none",
                    panel,
                    housing,
                    frame(0.0, 0.0, 1512.0, 950.0),
                    EdgeInsets::ZERO,
                ),
                (
                    "a window partly under the band has the part over it",
                    panel,
                    housing,
                    frame(100.0, 400.0, 800.0, 570.0),
                    top(20.0),
                ),
                (
                    "a window under the menu bar has none",
                    panel,
                    housing,
                    frame(100.0, 100.0, 800.0, 500.0),
                    EdgeInsets::ZERO,
                ),
                (
                    "a window that reaches past the screen's top has the band and no more",
                    panel,
                    housing,
                    frame(100.0, 400.0, 800.0, 882.0),
                    top(32.0),
                ),
                (
                    "a window wholly above the screen's top has none",
                    panel,
                    housing,
                    frame(100.0, 982.0, 800.0, 500.0),
                    EdgeInsets::ZERO,
                ),
                (
                    "a window beside the screen has none of its top band",
                    panel,
                    housing,
                    frame(1512.0, 482.0, 800.0, 500.0),
                    EdgeInsets::ZERO,
                ),
                (
                    "a band taller than the screen is the screen and no more",
                    panel,
                    top(5000.0),
                    frame(0.0, -200.0, 1512.0, 1400.0),
                    top(982.0),
                ),
                (
                    "a negative inset is none",
                    panel,
                    top(-32.0),
                    panel,
                    EdgeInsets::ZERO,
                ),
                (
                    "a screen with no housing gives none",
                    panel,
                    EdgeInsets::ZERO,
                    panel,
                    EdgeInsets::ZERO,
                ),
                (
                    "a screen beside the primary is measured from its own corner",
                    beside,
                    EdgeInsets::new(32.0, 0.0, 0.0, 10.0),
                    frame(-1508.0, 300.0, 1000.0, 982.0),
                    EdgeInsets::new(32.0, 0.0, 0.0, 6.0),
                ),
                (
                    "a content rectangle that is no number has none",
                    panel,
                    housing,
                    frame(0.0, f64::NAN, 1512.0, 982.0),
                    EdgeInsets::ZERO,
                ),
                (
                    "an inset that is no number is none",
                    panel,
                    top(f64::INFINITY),
                    panel,
                    EdgeInsets::ZERO,
                ),
            ];
            for (name, screen, unsafe_edges, content, expected) in rows {
                assert_eq!(
                    safe_area_on_screen(content, screen, unsafe_edges),
                    expected,
                    "{name}"
                );
            }
        }

        #[test]
        fn screen_safe_area_gate_table() {
            let failures = crate::version::gate::testing::row::<ScreenSafeArea>(
                "ScreenSafeArea",
                MacOSVersion::new(11, 99, 99),
                MacOSVersion::new(12, 0, 0),
                MacOSVersion::UNKNOWN,
            );
            assert!(failures.is_empty(), "{failures:#?}");
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod mode {
    //! Which [`WindowMode`] an `NSWindow` is in, the AppKit requests that take
    //! it to another.
    //!
    //! AppKit has no mode property: a window is full screen when its style mask
    //! says so, miniaturized when `isMiniaturized`, and zoomed (maximized) when its
    //! frame equals the standard frame. Zooming and full screen are toggles, so a
    //! request is sent only from the state it undoes.

    use std::time::{Duration, Instant};

    use flui_platform::WindowMode;

    use crate::window::state::{ModeFlags, mode_of};

    /// What AppKit says about a window, as plain flags.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct WindowFlags {
        /// `isVisible`: ordered on screen, covered or not.
        pub(crate) on_screen: bool,
        /// The style mask contains `NSWindowStyleMaskFullScreen`.
        pub(crate) fullscreen: bool,
        /// `isMiniaturized`.
        pub(crate) miniaturized: bool,
        /// `isZoomed`.
        pub(crate) zoomed: bool,
        /// The style mask contains `NSWindowStyleMaskResizable`.
        pub(crate) resizable: bool,
    }

    impl WindowFlags {
        /// Whether the window is shown: on screen, or in the Dock. A
        /// miniaturized window is not `isVisible`, but it was not hidden: the
        /// user sees it in the Dock. Covering is not hiding either; AppKit
        /// tells it apart in `occlusionState`, which is the snapshot's
        /// occlusion.
        pub(crate) const fn is_shown(self) -> bool {
            self.on_screen || self.miniaturized
        }

        /// Whether the window is zoomed in the sense that matters: `isZoomed` is
        /// also true for a window that cannot be resized, which is not maximized.
        pub(crate) const fn is_maximized(self) -> bool {
            self.zoomed && self.resizable
        }

        /// What these flags say of the window, which `mode_of` decides the mode
        /// from.
        ///
        /// `isZoomed` is also true for a window that cannot be resized and for
        /// one whose frame merely equals the standard frame, so a zoom counts
        /// only when the window is resizable. AppKit does not miniaturize a
        /// full-screen window (it leaves full screen first, see [`steps_to`]),
        /// so `isMiniaturized` counts only outside full screen: a window whose
        /// style mask says full screen is in full screen.
        pub(crate) const fn mode_flags(self) -> ModeFlags {
            ModeFlags {
                minimized: self.miniaturized && !self.fullscreen,
                fullscreen: self.fullscreen,
                maximized: self.is_maximized(),
            }
        }
    }

    /// One AppKit request on the way to a mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ModeStep {
        /// `deminiaturize:`.
        Deminiaturize,
        /// `toggleFullScreen:` out of full screen.
        ExitFullscreen,
        /// `zoom:` out of the zoomed state.
        Unzoom,
        /// `zoom:` into the zoomed state.
        Zoom,
        /// `miniaturize:`.
        Miniaturize,
        /// `toggleFullScreen:` into full screen.
        EnterFullscreen,
    }

    /// What a window with these flags honours of `every`, the commands an
    /// AppKit window takes in normal mode, while it is `heading` for a mode,
    /// if a step toward one animates.
    ///
    /// AppKit zooms and full-screens only a resizable window, restyles none and
    /// orders none out while it is full screen, and a window is made fixed-size
    /// only in normal mode (a fixed-size window reports a zoomed frame as
    /// normal, and the user could not un-zoom it). The snapshot says so, so
    /// admission refuses such a command before AppKit does. The mode that
    /// decides the last is the one the window is heading for: a window coming
    /// back from the Dock still reads as miniaturized while it animates, and a
    /// fixed size asked for in the same turn as the return is one for a normal
    /// window.
    pub(crate) fn capabilities_of(
        flags: WindowFlags,
        heading: Option<WindowMode>,
        every: flui_platform::WindowCapabilities,
    ) -> flui_platform::WindowCapabilities {
        // A window in this state has no such command: AppKit takes none for it.
        const ABSENT: flui_platform::WindowCapability =
            flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;

        let mut honoured = every.into_parts();
        if !flags.resizable {
            honoured.maximizes = ABSENT;
            honoured.enters_fullscreen = ABSENT;
        }
        if flags.fullscreen {
            honoured.sets_frame = ABSENT;
            honoured.hides = ABSENT;
        }
        let mode = heading.unwrap_or_else(|| mode_of(flags.mode_flags()));
        if flags.fullscreen || mode != WindowMode::Normal {
            honoured.sets_resizable = ABSENT;
        }
        honoured.into_capabilities()
    }

    /// The requests that take a window with these flags to `target`, in order.
    ///
    /// A window already in `target` needs none. Leaving full screen and leaving
    /// the Dock come first, since AppKit refuses to zoom or miniaturize a
    /// full-screen window and to zoom a miniaturized one. A zoomed window that is
    /// miniaturized or made full screen keeps its zoom, and zooming it again would
    /// undo it, so a request that would is left out.
    ///
    /// What a window looks like once it has left full screen is not known until it
    /// has (it may come back zoomed): the list for a window that is full screen is
    /// advisory past its first request, and [`next_batch`] cuts it there.
    pub(crate) fn steps_to(flags: WindowFlags, target: WindowMode) -> Vec<ModeStep> {
        use ModeStep::{Deminiaturize, EnterFullscreen, ExitFullscreen, Miniaturize, Unzoom, Zoom};

        let current = mode_of(flags.mode_flags());
        if current == target {
            return Vec::new();
        }
        let zoomed = flags.is_maximized();
        let mut requests = Vec::new();
        if flags.fullscreen {
            requests.push(ExitFullscreen);
        } else if flags.miniaturized {
            requests.push(Deminiaturize);
        }
        match target {
            WindowMode::Minimized => requests.push(Miniaturize),
            WindowMode::Maximized if !zoomed || flags.fullscreen => requests.push(Zoom),
            WindowMode::Fullscreen => requests.push(EnterFullscreen),
            WindowMode::Normal if zoomed && !flags.fullscreen => requests.push(Unzoom),
            // Normal with nothing zoomed, a zoomed window asked to be maximized,
            // and a mode added later: nothing more to send.
            _ => {}
        }
        requests
    }

    impl ModeStep {
        /// Whether AppKit animates this step: the window is in between until its
        /// `windowDid…` notification arrives, and a toggle sent meanwhile is
        /// ignored. Zooming is not animated in that sense; its end is its frame.
        pub(crate) const fn animates(self) -> bool {
            matches!(
                self,
                Self::Deminiaturize
                    | Self::Miniaturize
                    | Self::ExitFullscreen
                    | Self::EnterFullscreen
            )
        }

        /// Whether the steps after this one wait for it to finish: what the window
        /// looks like once it has left full screen or the Dock is only known then.
        pub(crate) const fn holds_back_the_rest(self) -> bool {
            matches!(self, Self::ExitFullscreen | Self::Deminiaturize)
        }
    }

    /// The requests to send now, and whether the mode is asked for again once
    /// AppKit has finished the last of them (`windowDidExitFullScreen:`,
    /// `windowDidDeminiaturize:`), from the window's new state.
    pub(crate) fn next_batch(requests: &[ModeStep]) -> (&[ModeStep], bool) {
        match requests
            .iter()
            .position(|request| request.holds_back_the_rest())
        {
            Some(index) => (&requests[..=index], true),
            None => (requests, false),
        }
    }

    /// How long a window counts as still animating a full-screen or Dock step when
    /// the notification that ends it has not come. Past it a mode command is sent
    /// instead of held, so a step AppKit silently refused cannot hold the window
    /// for good.
    pub(crate) const ANIMATION_LIMIT: Duration = Duration::from_secs(3);

    /// A command held back while the window heads for the mode it may be
    /// carried out in, and carried out once the step ends.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum HeldCommand {
        /// Stop being resizable.
        FixedSize,
    }

    /// What a window asked to be fixed in size does now.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum FixedSize {
        /// Restyle it now.
        Apply,
        /// Restyle it once the step taking it to normal mode ends.
        Held,
        /// Refuse, saying why.
        Refused(&'static str),
    }

    /// What a window does once the step that animated ends: plan the held
    /// mode again from its new flags, then carry out the held commands, in
    /// the order they arrived.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub(crate) struct AfterStep {
        pub(crate) mode: Option<WindowMode>,
        pub(crate) commands: Vec<HeldCommand>,
    }

    /// Why a window is not made fixed-size in another mode.
    const FIXED_SIZE_IN_NORMAL_MODE: &str = "a window is made fixed-size only in normal mode";

    /// The order in which a window's mode commands reach AppKit.
    ///
    /// AppKit ignores a toggle sent while a full-screen or Dock step animates, and
    /// what a window looks like after one is only known after. So a command that
    /// arrives during one, and the rest of a mode whose first step is one, are held
    /// here and planned again from the window's flags when the step's notification
    /// arrives. The newest command wins, and it replaces the mode a hidden window
    /// was to enter when first shown. A style command for the mode the window is
    /// heading to waits with it, behind the held mode; a newer mode command drops
    /// it, and so does a step that outlived [`ANIMATION_LIMIT`], so no old
    /// obligation fires on a later step of the user's own.
    #[derive(Debug, Default)]
    pub(crate) struct ModeSequence {
        /// The mode held back until the animating step ends.
        held: Option<WindowMode>,
        /// The commands held back until the animating step ends, in arrival
        /// order, carried out after the held mode.
        held_commands: Vec<HeldCommand>,
        /// When the step that is animating started.
        animating_since: Option<Instant>,
        /// The mode the last command sent the window toward; while a step
        /// animates, the window's mode for what it may be told next.
        heading: Option<WindowMode>,
        /// The mode a window that opened hidden enters when it is first shown.
        when_shown: Option<WindowMode>,
        /// The mode the window last entered full screen from, zoomed or
        /// normal, which AppKit puts back as it leaves full screen.
        fullscreen_from: Option<WindowMode>,
    }

    impl ModeSequence {
        /// The steps to send now to take a window with `flags` to `target`, at
        /// `now`. A style command held for an older target is dropped.
        pub(crate) fn command(
            &mut self,
            now: Instant,
            flags: WindowFlags,
            target: WindowMode,
        ) -> Vec<ModeStep> {
            self.when_shown = None;
            self.held_commands.clear();
            if self.animates(now) {
                self.held = Some(target);
                self.heading = Some(target);
                return Vec::new();
            }
            let steps = steps_to(flags, target);
            let (batch, asks_again) = next_batch(&steps);
            self.held = asks_again.then_some(target);
            self.animating_since = batch.iter().any(|step| step.animates()).then_some(now);
            // Only a command that leaves a step animating says where the
            // window is heading; one AppKit carried out at once leaves its
            // flags to say it, and a step the user starts later is not one
            // toward this target.
            self.heading = self.animating_since.is_some().then_some(target);
            batch.to_vec()
        }

        /// Whether a step started at most [`ANIMATION_LIMIT`] before `now` is
        /// still animating.
        fn animates(&self, now: Instant) -> bool {
            self.animating_since
                .is_some_and(|since| now.saturating_duration_since(since) < ANIMATION_LIMIT)
        }

        /// The mode the window is heading for while a step toward it
        /// animates, at `now`; `None` when nothing animates, and the window's
        /// flags say its mode.
        pub(crate) fn heading(&self, now: Instant) -> Option<WindowMode> {
            if self.animates(now) {
                self.heading
            } else {
                None
            }
        }

        /// A step that outlived [`ANIMATION_LIMIT`] at `now` gives up: what
        /// it said of where the window was heading, and the commands held for
        /// it. Answers whether that changed anything, so the window's
        /// published capabilities are read again.
        pub(crate) fn expire(&mut self, now: Instant) -> bool {
            if self.animating_since.is_none() || self.animates(now) {
                return false;
            }
            self.animating_since = None;
            self.heading = None;
            self.held_commands.clear();
            true
        }

        /// A step that animates has started, from this backend or from the
        /// user. A step that outlived the limit gives up first, so its held
        /// commands do not land on this one.
        pub(crate) fn step_started(&mut self, now: Instant) {
            self.expire(now);
            self.animating_since = Some(now);
        }

        /// AppKit starts a full-screen transition at `now`, `entering` it or
        /// leaving it (`windowWillEnterFullScreen:`,
        /// `windowWillExitFullScreen:`), for a window with `flags`: the step
        /// starts, and the answer is the mode the transition lands in, which
        /// the window's snapshot waits for. A transition a command sent lands
        /// where the command heads. One the user started (the green button,
        /// the system's full-screen shortcut) lands in full screen
        /// as it enters, and as it leaves, in the mode the window entered full
        /// screen from, zoomed or normal, which AppKit puts back.
        pub(crate) fn fullscreen_transition(
            &mut self,
            now: Instant,
            entering: bool,
            flags: WindowFlags,
        ) -> WindowMode {
            self.expire(now);
            let heading = self.heading(now);
            self.step_started(now);
            if entering {
                // The frame is still the one the window had before.
                self.fullscreen_from = Some(if flags.is_maximized() {
                    WindowMode::Maximized
                } else {
                    WindowMode::Normal
                });
            }
            match heading {
                Some(target) => target,
                None if entering => WindowMode::Fullscreen,
                None => self.fullscreen_from.unwrap_or(WindowMode::Normal),
            }
        }

        /// The step that was animating is over, or failed: the window's flags
        /// say its mode again.
        pub(crate) fn step_ended(&mut self) {
            self.animating_since = None;
            self.heading = None;
        }

        /// What the window does now that the step ended: the held mode, then
        /// the held commands, in arrival order.
        pub(crate) fn take_after_step(&mut self) -> AfterStep {
            AfterStep {
                mode: self.held.take(),
                commands: std::mem::take(&mut self.held_commands),
            }
        }

        /// A window with `flags` asked, at `now`, to be fixed in size. A
        /// window that is no longer resizable reports a zoomed frame as normal
        /// and cannot be un-zoomed by the user, so it is restyled only in
        /// normal mode; heading there, it waits for the step to end, since
        /// AppKit's flags still say the mode it is leaving and a restyle
        /// mid-transition leaves it in that mode.
        pub(crate) fn fix_size(&mut self, now: Instant, flags: WindowFlags) -> FixedSize {
            self.expire(now);
            match self.heading(now) {
                Some(WindowMode::Normal) => {
                    self.held_commands.push(HeldCommand::FixedSize);
                    FixedSize::Held
                }
                None if mode_of(flags.mode_flags()) == WindowMode::Normal => FixedSize::Apply,
                Some(_) | None => FixedSize::Refused(FIXED_SIZE_IN_NORMAL_MODE),
            }
        }

        /// The window was made resizable after all: a held fixed size is
        /// dropped, the newer command winning.
        pub(crate) fn make_resizable(&mut self) {
            self.held_commands
                .retain(|command| *command != HeldCommand::FixedSize);
        }

        /// A window that opened hidden enters `mode` when it is first shown.
        pub(crate) fn enter_when_shown(&mut self, mode: WindowMode) {
            self.when_shown = Some(mode);
        }

        /// The mode a hidden window enters now that it is shown, if no mode command
        /// came first.
        pub(crate) fn take_when_shown(&mut self) -> Option<WindowMode> {
            self.when_shown.take()
        }
    }

    /// The read a window owes at the instant its wait for a mode change ends
    /// (`WindowStateCell::mode_deadline`), which nothing from AppKit marks.
    ///
    /// The end moves: a newer mode request replaces the wait, a read that
    /// finds the mode asked shortens it, a transition's end lengthens it.
    /// One timer is live at a time, the one armed for the end the wait has
    /// now; a timer armed for an end the wait no longer has reads nothing
    /// when it fires, so a window never reads once per request.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct WaitEndRead {
        /// The end of the wait the live timer was armed for.
        armed_for: Option<Instant>,
    }

    impl WaitEndRead {
        /// The wait ends at `end` now, or there is none. Answers how long
        /// after `now` a timer for that end fires, when one is to be armed:
        /// `None` when the live timer already serves `end`, or nothing is
        /// waited for.
        pub(crate) fn follow(&mut self, end: Option<Instant>, now: Instant) -> Option<Duration> {
            if self.armed_for == end {
                return None;
            }
            self.armed_for = end;
            end.map(|end| end.saturating_duration_since(now))
        }

        /// A timer armed for `end` fired: whether it is the live one, whose
        /// read the window makes now. After it no timer is live, so the read
        /// arms the next if the wait goes on.
        pub(crate) fn fired(&mut self, end: Instant) -> bool {
            let live = self.armed_for == Some(end);
            if live {
                self.armed_for = None;
            }
            live
        }
    }

    #[cfg(test)]
    mod tests {
        use WindowMode::{Fullscreen, Maximized, Minimized, Normal};

        use super::*;

        /// The flags a row names: `V` on screen, `F` full screen, `M`
        /// miniaturized, `Z` zoomed, `R` resizable; anything else is off.
        fn flags(letters: &str) -> WindowFlags {
            WindowFlags {
                on_screen: letters.contains('V'),
                fullscreen: letters.contains('F'),
                miniaturized: letters.contains('M'),
                zoomed: letters.contains('Z'),
                resizable: letters.contains('R'),
            }
        }

        #[test]
        fn flags_become_a_mode() {
            let rows = [
                ("FR", Fullscreen),
                ("FMZR", Fullscreen),
                ("MR", Minimized),
                ("MZR", Minimized),
                ("ZR", Maximized),
                // A fixed-size window reports itself zoomed; it is not maximized.
                ("Z", Normal),
                ("R", Normal),
                ("", Normal),
            ];
            for (letters, expected) in rows {
                assert_eq!(
                    mode_of(flags(letters).mode_flags()),
                    expected,
                    "flags {letters:?}"
                );
            }
        }

        #[test]
        fn a_miniaturized_window_is_shown() {
            for (letters, shown) in [
                ("VR", true),
                ("VZR", true),
                ("VFR", true),
                // In the Dock: not `isVisible`, and still shown.
                ("MR", true),
                // Ordered out.
                ("R", false),
                ("", false),
            ] {
                assert_eq!(flags(letters).is_shown(), shown, "flags {letters:?}");
            }
        }

        #[test]
        fn a_mode_is_reached_by_the_requests_that_undo_the_current_one() {
            use ModeStep::{
                Deminiaturize, EnterFullscreen, ExitFullscreen, Miniaturize, Unzoom, Zoom,
            };

            // (flags of the window, mode asked for, requests)
            let rows: &[(&str, WindowMode, &[ModeStep])] = &[
                ("R", Normal, &[]),
                ("R", Minimized, &[Miniaturize]),
                ("R", Maximized, &[Zoom]),
                ("R", Fullscreen, &[EnterFullscreen]),
                ("MR", Normal, &[Deminiaturize]),
                ("MR", Minimized, &[]),
                ("MR", Maximized, &[Deminiaturize, Zoom]),
                ("MR", Fullscreen, &[Deminiaturize, EnterFullscreen]),
                // A window miniaturized from the zoomed state is still zoomed.
                ("MZR", Normal, &[Deminiaturize, Unzoom]),
                ("MZR", Maximized, &[Deminiaturize]),
                ("ZR", Normal, &[Unzoom]),
                ("ZR", Minimized, &[Miniaturize]),
                ("ZR", Maximized, &[]),
                ("ZR", Fullscreen, &[EnterFullscreen]),
                ("FR", Normal, &[ExitFullscreen]),
                ("FR", Minimized, &[ExitFullscreen, Miniaturize]),
                ("FR", Maximized, &[ExitFullscreen, Zoom]),
                ("FR", Fullscreen, &[]),
                // Leaving full screen from a zoomed window must not zoom it again.
                ("FZR", Normal, &[ExitFullscreen]),
            ];
            for (letters, target, expected) in rows {
                assert_eq!(
                    steps_to(flags(letters), *target),
                    *expected,
                    "{letters:?} to {target:?}"
                );
            }
        }

        #[test]
        fn a_request_that_animates_away_holds_back_the_ones_after_it() {
            use ModeStep::{Deminiaturize, EnterFullscreen, ExitFullscreen, Miniaturize, Zoom};

            // (requests, sent now, whether the mode is asked for again afterwards)
            let rows: [(&[ModeStep], &[ModeStep], bool); 6] = [
                (&[], &[], false),
                (&[Zoom], &[Zoom], false),
                // What the window is like after leaving full screen is only known
                // after, so even a last request of this kind asks again.
                (&[ExitFullscreen], &[ExitFullscreen], true),
                (&[Deminiaturize], &[Deminiaturize], true),
                (&[ExitFullscreen, Miniaturize], &[ExitFullscreen], true),
                (&[Deminiaturize, EnterFullscreen], &[Deminiaturize], true),
            ];
            for (requests, now, asks_again) in rows {
                assert_eq!(next_batch(requests), (now, asks_again), "{requests:?}");
            }
        }

        #[test]
        fn full_screen_and_the_dock_animate_and_zooming_does_not() {
            use ModeStep::{
                Deminiaturize, EnterFullscreen, ExitFullscreen, Miniaturize, Unzoom, Zoom,
            };

            // (step, animates, the steps after it wait)
            let rows = [
                (Deminiaturize, true, true),
                (Miniaturize, true, false),
                (ExitFullscreen, true, true),
                (EnterFullscreen, true, false),
                (Zoom, false, false),
                (Unzoom, false, false),
            ];
            for (step, animates, holds_back) in rows {
                assert_eq!(step.animates(), animates, "{step:?} animates");
                assert_eq!(
                    step.holds_back_the_rest(),
                    holds_back,
                    "{step:?} holds back"
                );
            }
        }

        fn at(start: Instant, seconds: u64) -> Instant {
            start + Duration::from_secs(seconds)
        }

        #[test]
        fn a_command_during_a_step_that_animates_is_held_and_the_newest_wins() {
            let start = Instant::now();
            let mut sequence = ModeSequence::default();
            // Full screen starts: the step is sent and the window animates.
            assert_eq!(
                sequence.command(start, flags("R"), Fullscreen),
                [ModeStep::EnterFullscreen]
            );
            // Two commands arrive meanwhile: nothing is sent, the newest is held.
            assert_eq!(sequence.command(at(start, 1), flags("FR"), Minimized), []);
            assert_eq!(sequence.command(at(start, 1), flags("FR"), Normal), []);
            // The step ends; the held mode is commanded again from the real flags.
            sequence.step_ended();
            assert_eq!(sequence.take_after_step().mode, Some(Normal));
            assert_eq!(
                sequence.take_after_step().mode,
                None,
                "a held mode is taken once"
            );
            assert_eq!(
                sequence.command(at(start, 2), flags("FR"), Normal),
                [ModeStep::ExitFullscreen]
            );
        }

        #[test]
        fn the_rest_of_a_mode_waits_for_the_step_it_depends_on() {
            let start = Instant::now();
            let mut sequence = ModeSequence::default();
            assert_eq!(
                sequence.command(start, flags("FR"), Minimized),
                [ModeStep::ExitFullscreen]
            );
            sequence.step_ended();
            assert_eq!(sequence.take_after_step().mode, Some(Minimized));
            assert_eq!(
                sequence.command(at(start, 1), flags("R"), Minimized),
                [ModeStep::Miniaturize]
            );
            assert_eq!(
                sequence.take_after_step().mode,
                None,
                "nothing is left to ask again"
            );
        }

        #[test]
        fn a_step_that_never_ends_stops_holding_commands() {
            let start = Instant::now();
            let mut sequence = ModeSequence::default();
            sequence.step_started(start);
            assert_eq!(sequence.command(at(start, 1), flags("R"), Maximized), []);
            // AppKit refused the step and sent no notification.
            assert_eq!(
                sequence.command(start + ANIMATION_LIMIT, flags("R"), Maximized),
                [ModeStep::Zoom]
            );
        }

        /// A full-screen transition lands where the command that sent it
        /// heads; one the user started lands in full screen, and back in the
        /// zoomed state or normal mode the window entered it from.
        #[test]
        fn a_fullscreen_transition_lands_where_it_heads_or_where_it_came_from() {
            let start = Instant::now();
            // (the case, the command before, the flags as the transition
            // enters, as it leaves, where entering and leaving land)
            let table = [
                ("the user's, from normal", None, "R", (Fullscreen, Normal)),
                (
                    "the user's, from zoomed",
                    None,
                    "ZR",
                    (Fullscreen, Maximized),
                ),
                (
                    "a command's to full screen",
                    Some(Fullscreen),
                    "R",
                    (Fullscreen, Normal),
                ),
            ];
            for (case, command, entering_flags, (enters, leaves)) in table {
                let mut sequence = ModeSequence::default();
                if let Some(mode) = command {
                    sequence.command(start, flags(entering_flags), mode);
                }
                let entered = sequence.fullscreen_transition(start, true, flags(entering_flags));
                assert_eq!(entered, enters, "{case}: entering");
                sequence.step_ended();
                let left = sequence.fullscreen_transition(at(start, 1), false, flags("FR"));
                assert_eq!(left, leaves, "{case}: leaving");
            }
            // A command out of full screen heads where it asked, whatever
            // the window came from.
            let mut sequence = ModeSequence::default();
            sequence.fullscreen_transition(start, true, flags("ZR"));
            sequence.step_ended();
            assert_eq!(
                sequence.command(at(start, 1), flags("FR"), Normal),
                [ModeStep::ExitFullscreen]
            );
            assert_eq!(
                sequence.fullscreen_transition(at(start, 1), false, flags("FR")),
                Normal
            );
        }

        /// One timer reads the window at the end of its wait: the end a
        /// timer already serves arms no second, an end that moved arms
        /// another and the timer of the end before reads nothing, and the
        /// timer that reads leaves none live.
        #[test]
        fn one_timer_reads_a_window_at_the_end_of_its_wait() {
            let now = Instant::now();
            let (animation, settled) = (at(now, 3), at(now, 1));
            let mut read = WaitEndRead::default();
            assert_eq!(read.follow(None, now), None, "nothing is waited for");
            assert_eq!(
                read.follow(Some(animation), now),
                Some(Duration::from_secs(3))
            );
            assert_eq!(read.follow(Some(animation), now), None, "its timer is live");
            // A read found the mode asked: the wait ends sooner.
            assert_eq!(
                read.follow(Some(settled), now),
                Some(Duration::from_secs(1))
            );
            assert!(!read.fired(animation), "an end the wait no longer has");
            assert!(read.fired(settled));
            assert!(!read.fired(settled), "a timer reads once");
            // The timer's read left the wait standing: another is armed, at
            // once for an end already past.
            assert_eq!(read.follow(Some(settled), at(now, 2)), Some(Duration::ZERO));
            assert_eq!(read.follow(None, at(now, 2)), None, "the wait ended");
            assert!(!read.fired(settled), "a wait that ended reads nothing");
        }

        #[test]
        fn a_mode_command_replaces_the_mode_a_hidden_window_was_to_enter() {
            let start = Instant::now();
            let mut sequence = ModeSequence::default();
            sequence.enter_when_shown(Fullscreen);
            assert_eq!(sequence.command(start, flags("R"), Normal), []);
            assert_eq!(sequence.take_when_shown(), None);

            sequence.enter_when_shown(Fullscreen);
            assert_eq!(sequence.take_when_shown(), Some(Fullscreen));
            assert_eq!(sequence.take_when_shown(), None, "it is entered once");
        }

        #[test]
        fn a_window_honours_the_mode_and_style_commands_its_flags_allow() {
            use flui_platform::WindowCapability::{self, Native};
            const ABSENT: WindowCapability = WindowCapability::NOT_ON_THIS_PLATFORM;
            use flui_platform::WindowCapabilities;

            let mut every = WindowCapabilities::NONE.into_parts();
            every.maximizes = Native;
            every.enters_fullscreen = Native;
            every.sets_resizable = Native;
            every.sets_frame = Native;
            every.hides = Native;
            let every = every.into_capabilities();
            /// What a window with `flags` honours.
            #[derive(Debug, PartialEq)]
            struct Row {
                flags: &'static str,
                maximizes: WindowCapability,
                enters_fullscreen: WindowCapability,
                sets_resizable: WindowCapability,
                sets_frame: WindowCapability,
                hides: WindowCapability,
            }
            let rows = [
                Row {
                    flags: "R",
                    maximizes: Native,
                    enters_fullscreen: Native,
                    sets_resizable: Native,
                    sets_frame: Native,
                    hides: Native,
                },
                // A fixed-size window is neither zoomed nor made full screen.
                Row {
                    flags: "",
                    maximizes: ABSENT,
                    enters_fullscreen: ABSENT,
                    sets_resizable: Native,
                    sets_frame: Native,
                    hides: Native,
                },
                Row {
                    flags: "Z",
                    maximizes: ABSENT,
                    enters_fullscreen: ABSENT,
                    sets_resizable: Native,
                    sets_frame: Native,
                    hides: Native,
                },
                // Made fixed-size only from normal mode.
                Row {
                    flags: "ZR",
                    maximizes: Native,
                    enters_fullscreen: Native,
                    sets_resizable: ABSENT,
                    sets_frame: Native,
                    hides: Native,
                },
                Row {
                    flags: "MR",
                    maximizes: Native,
                    enters_fullscreen: Native,
                    sets_resizable: ABSENT,
                    sets_frame: Native,
                    hides: Native,
                },
                Row {
                    flags: "M",
                    maximizes: ABSENT,
                    enters_fullscreen: ABSENT,
                    sets_resizable: ABSENT,
                    sets_frame: Native,
                    hides: Native,
                },
                // Not restyled, nor ordered out, while full screen.
                Row {
                    flags: "FR",
                    maximizes: Native,
                    enters_fullscreen: Native,
                    sets_resizable: ABSENT,
                    sets_frame: ABSENT,
                    hides: ABSENT,
                },
            ];
            for expected in rows {
                let honoured = capabilities_of(flags(expected.flags), None, every);
                let actual = Row {
                    flags: expected.flags,
                    maximizes: honoured.maximizes(),
                    enters_fullscreen: honoured.enters_fullscreen(),
                    sets_resizable: honoured.sets_resizable(),
                    sets_frame: honoured.sets_frame(),
                    hides: honoured.hides(),
                };
                assert_eq!(actual, expected);
            }
        }

        /// A window coming back from the Dock still reads as miniaturized
        /// while it animates; a fixed size asked for meanwhile is one for the
        /// normal window it is heading to. A command AppKit carried out at
        /// once, a step that ended and one that outlived the limit leave the
        /// flags to say the mode.
        #[test]
        fn a_window_heading_for_normal_may_be_made_fixed_size() {
            use flui_platform::WindowCapability::{self, Native};
            const ABSENT: WindowCapability = WindowCapability::NOT_ON_THIS_PLATFORM;
            use flui_platform::WindowCapabilities;

            let mut every = WindowCapabilities::NONE.into_parts();
            every.sets_resizable = Native;
            let every = every.into_capabilities();
            let fixed = |flags: WindowFlags, heading| {
                capabilities_of(flags, heading, every).sets_resizable()
            };
            let now = Instant::now();

            let mut sequence = ModeSequence::default();
            let steps = sequence.command(now, flags("MR"), Normal);
            assert_eq!(steps, [ModeStep::Deminiaturize]);
            assert_eq!(sequence.heading(now), Some(Normal));
            assert_eq!(fixed(flags("MR"), sequence.heading(now)), Native);
            assert_eq!(
                fixed(flags("MR"), None),
                ABSENT,
                "the flags alone say miniaturized"
            );
            assert_eq!(
                sequence.heading(now + ANIMATION_LIMIT),
                None,
                "a step past the limit no longer says where the window goes"
            );
            sequence.step_ended();
            assert_eq!(sequence.heading(now), None);

            let mut sequence = ModeSequence::default();
            assert_eq!(
                sequence.command(now, flags("ZR"), Normal),
                [ModeStep::Unzoom]
            );
            assert_eq!(
                sequence.heading(now),
                None,
                "an un-zoom is carried out at once"
            );

            let mut sequence = ModeSequence::default();
            sequence.command(now, flags("R"), Minimized);
            assert_eq!(sequence.heading(now), Some(Minimized));
            assert_eq!(
                fixed(flags("R"), sequence.heading(now)),
                ABSENT,
                "heading for the Dock"
            );
        }

        /// A fixed size asked for on the way to normal mode waits for the
        /// step to end, and is carried out then, once; once there, it is
        /// carried out at once. A newer resizable drops it, and one asked for
        /// heading anywhere else is refused, not held.
        #[test]
        fn a_fixed_size_waits_for_the_step_to_normal_mode() {
            let now = Instant::now();
            let mut sequence = ModeSequence::default();
            sequence.command(now, flags("MR"), Normal);
            assert_eq!(sequence.fix_size(now, flags("MR")), FixedSize::Held);
            sequence.step_ended();
            assert_eq!(
                sequence.take_after_step().commands,
                [HeldCommand::FixedSize],
                "carried out once the step ends"
            );
            assert_eq!(sequence.take_after_step(), AfterStep::default(), "and once");
            assert_eq!(
                sequence.fix_size(now, flags("R")),
                FixedSize::Apply,
                "in normal mode"
            );

            let mut sequence = ModeSequence::default();
            sequence.command(now, flags("MR"), Normal);
            sequence.fix_size(now, flags("MR"));
            sequence.make_resizable();
            sequence.step_ended();
            assert!(
                sequence.take_after_step().commands.is_empty(),
                "the newer resizable wins"
            );

            let mut sequence = ModeSequence::default();
            sequence.command(now, flags("R"), Minimized);
            assert!(matches!(
                sequence.fix_size(now, flags("R")),
                FixedSize::Refused(_)
            ));
            sequence.step_ended();
            assert!(
                sequence.take_after_step().commands.is_empty(),
                "refused, not held"
            );
        }

        /// The step ends: the held mode is planned first, then the held
        /// commands, in the order they arrived, so a fixed size meant for the
        /// normal window the held mode leads to lands after it.
        #[test]
        fn the_held_mode_comes_before_the_held_commands() {
            let now = Instant::now();
            let mut sequence = ModeSequence::default();
            // A zoomed window in full screen: leaving it first, then un-zooming.
            assert_eq!(
                sequence.command(now, flags("FZR"), Normal),
                [ModeStep::ExitFullscreen]
            );
            assert_eq!(sequence.fix_size(now, flags("FZR")), FixedSize::Held);
            sequence.step_ended();
            assert_eq!(
                sequence.take_after_step(),
                AfterStep {
                    mode: Some(Normal),
                    commands: vec![HeldCommand::FixedSize],
                }
            );
        }

        /// No old obligation fires late: a newer mode command drops the held
        /// commands, and so does a step that outlived the limit, before a
        /// later step of the user's own starts.
        #[test]
        fn a_held_command_is_dropped_by_a_newer_mode_or_the_limit() {
            let now = Instant::now();

            let mut sequence = ModeSequence::default();
            sequence.command(now, flags("MR"), Normal);
            sequence.fix_size(now, flags("MR"));
            sequence.command(now, flags("MR"), Maximized);
            sequence.step_ended();
            let after = sequence.take_after_step();
            assert_eq!(after.mode, Some(Maximized), "the newer mode is held");
            assert!(
                after.commands.is_empty(),
                "the fixed size went with the older mode"
            );

            let mut sequence = ModeSequence::default();
            sequence.command(now, flags("MR"), Normal);
            sequence.fix_size(now, flags("MR"));
            let late = now + ANIMATION_LIMIT;
            assert!(sequence.expire(late), "the step gave up");
            assert!(!sequence.expire(late), "once");
            assert_eq!(sequence.heading(late), None);
            sequence.step_started(late);
            sequence.step_ended();
            assert!(
                sequence.take_after_step().commands.is_empty(),
                "the user's own step later carries out nothing old"
            );
        }

        /// A window still full screen is not made fixed-size, whatever mode
        /// it heads for: AppKit restyles no full-screen window.
        #[test]
        fn a_full_screen_window_heading_for_normal_stays_resizable() {
            use flui_platform::WindowCapability;
            const ABSENT: WindowCapability = WindowCapability::NOT_ON_THIS_PLATFORM;
            use flui_platform::WindowCapabilities;

            let mut every = WindowCapabilities::NONE.into_parts();
            every.sets_resizable = flui_platform::WindowCapability::Native;
            let every = every.into_capabilities();
            let honoured = capabilities_of(flags("FR"), Some(Normal), every);
            assert_eq!(honoured.sets_resizable(), ABSENT);
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod title_bar {
    //! How an `NSWindow` whose application draws the title bar is styled
    //! (ADR-0286 §8), and where its traffic lights go when the application
    //! moves them.
    //!
    //! The title bar of such a window is the system's, made transparent, with
    //! the content view reaching under it (`fullSizeContentView`), so AppKit
    //! keeps the frame: the shadow, the rounded corners, the resize borders,
    //! full screen and tiling. Moving the buttons down grows the title bar's
    //! container by as much, as AppKit lays the buttons out from its bottom
    //! edge, so they stay inside it and keep answering.

    use flui_foundation::geometry::Point;
    use flui_platform::{ControlsOffset, SystemControls, WindowFrame};

    /// The style a frame asks of an `NSWindow`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(crate) struct FrameStyle {
        /// `NSWindowStyleMaskTitled`: the window has the system's title bar
        /// and traffic lights, drawn or not.
        pub(crate) titled: bool,
        /// `NSWindowStyleMaskFullSizeContentView`, a transparent title bar
        /// and a hidden title: the application draws under the bar.
        pub(crate) app_title_bar: bool,
        /// The traffic lights over the application's bar; `None` on a system
        /// title bar or no frame.
        pub(crate) controls: Option<SystemControls>,
    }

    impl FrameStyle {
        /// The style `frame` asks for.
        pub(crate) const fn of(frame: WindowFrame) -> Self {
            match frame {
                WindowFrame::AppTitleBar(bar) => Self {
                    titled: true,
                    app_title_bar: true,
                    controls: Some(bar.system_controls()),
                },
                WindowFrame::None => Self {
                    titled: false,
                    app_title_bar: false,
                    controls: None,
                },
                // `System`, and a frame the contract gains later.
                _ => Self {
                    titled: true,
                    app_title_bar: false,
                    controls: None,
                },
            }
        }
    }

    /// Where the system lays the traffic lights out, read once before
    /// anything moved them: the title bar container's height, and each
    /// button's origin in it (AppKit's bottom-left coordinates), close,
    /// minimize and zoom.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(crate) struct ControlsLayout {
        pub(crate) bar_height: f64,
        pub(crate) buttons: [Point<f64>; 3],
    }

    impl ControlsLayout {
        /// The layout moved by `offset`: the bar grows down by `offset.down()`
        /// and the buttons, which keep their distance from its bottom edge,
        /// come down with it; they move `offset.along()` toward the trailing
        /// edge, which is the left one in a right-to-left layout.
        pub(crate) fn moved(self, offset: ControlsOffset, right_to_left: bool) -> Self {
            let along = if right_to_left {
                -offset.along()
            } else {
                offset.along()
            };
            Self {
                bar_height: self.bar_height + offset.down(),
                buttons: self
                    .buttons
                    .map(|origin| Point::new(origin.x + along, origin.y)),
            }
        }

        /// The layout `controls` ask for: the system's own, or moved by an
        /// offset; `None` when the buttons are hidden.
        pub(crate) fn for_controls(
            self,
            controls: SystemControls,
            right_to_left: bool,
        ) -> Option<Self> {
            match controls {
                SystemControls::Offset(offset) => Some(self.moved(offset, right_to_left)),
                SystemControls::Hidden => None,
                // `Shown`, and controls the contract gains later.
                _ => Some(self),
            }
        }

        /// The bottom edge of the bar's container in a window `window_height`
        /// points tall: the container hangs from the window's top edge.
        pub(crate) fn bar_bottom(self, window_height: f64) -> f64 {
            window_height - self.bar_height
        }
    }

    #[cfg(test)]
    mod tests {
        use flui_foundation::geometry::Point;
        use flui_platform::{AppTitleBar, ControlsOffset, SystemControls, WindowFrame};

        use super::{ControlsLayout, FrameStyle};

        #[test]
        fn each_frame_asks_its_style_of_the_window() {
            let offset =
                SystemControls::Offset(ControlsOffset::try_new(12.0, 8.0).expect("a valid offset"));
            let cases = [
                (WindowFrame::System, (true, false, None)),
                (WindowFrame::None, (false, false, None)),
                (
                    WindowFrame::AppTitleBar(AppTitleBar::new()),
                    (true, true, Some(SystemControls::Shown)),
                ),
                (
                    WindowFrame::AppTitleBar(
                        AppTitleBar::new().with_system_controls(SystemControls::Hidden),
                    ),
                    (true, true, Some(SystemControls::Hidden)),
                ),
                (
                    WindowFrame::AppTitleBar(AppTitleBar::new().with_system_controls(offset)),
                    (true, true, Some(offset)),
                ),
            ];
            for (frame, (titled, app_title_bar, controls)) in cases {
                assert_eq!(
                    FrameStyle::of(frame),
                    FrameStyle {
                        titled,
                        app_title_bar,
                        controls
                    },
                    "{frame:?}"
                );
            }
        }

        #[test]
        fn moved_traffic_lights_stay_inside_a_bar_that_grows_down() {
            let system = ControlsLayout {
                bar_height: 28.0,
                buttons: [
                    Point::new(7.0, 6.0),
                    Point::new(27.0, 6.0),
                    Point::new(47.0, 6.0),
                ],
            };
            let offset = ControlsOffset::try_new(12.0, 10.0).expect("a valid offset");
            let shown = system.for_controls(SystemControls::Shown, false);
            assert_eq!(shown, Some(system), "shown, the system's own layout");
            assert_eq!(
                shown.map(|layout| layout.bar_bottom(600.0)),
                Some(572.0),
                "the bar hangs from the window's top edge"
            );
            assert_eq!(system.for_controls(SystemControls::Hidden, false), None);

            let moved = system
                .for_controls(SystemControls::Offset(offset), false)
                .expect("moved buttons are shown");
            assert_eq!(moved.bar_height, 38.0, "the bar grows by the offset down");
            assert_eq!(moved.bar_bottom(600.0), 562.0);
            assert_eq!(
                moved.buttons,
                [
                    Point::new(19.0, 6.0),
                    Point::new(39.0, 6.0),
                    Point::new(59.0, 6.0)
                ],
                "the buttons keep their height above the bar's bottom, so they come down with it"
            );

            let mirrored = system
                .for_controls(SystemControls::Offset(offset), true)
                .expect("moved buttons are shown");
            assert_eq!(
                mirrored.buttons[0],
                Point::new(-5.0, 6.0),
                "right to left, the trailing edge is the left one"
            );
        }
    }
}
#[cfg(any(target_os = "macos", test))]
pub(crate) mod surface {
    //! When an `NSWindow`'s surface is seen, from its occlusion state. The
    //! delegate reads `occlusionState` into the window's snapshot.

    /// `NSWindowOcclusionStateVisible` (`NSWindow.h`: `1 << 1`) — the only bit
    /// AppKit defines in `NSWindowOcclusionState`.
    pub(crate) const OCCLUSION_STATE_VISIBLE: u64 = 1 << 1;

    /// Whether an `NSWindowOcclusionState` raw value means the window's surface
    /// is seen. AppKit reports "visible" as a positive bit (set when at least
    /// part of the window is on screen and composed), so the snapshot's
    /// visibility is the bit itself — no
    /// negation, unlike winit's `Occluded` event.
    #[must_use]
    pub(crate) const fn occlusion_state_is_visible(occlusion_state: u64) -> bool {
        occlusion_state & OCCLUSION_STATE_VISIBLE != 0
    }

    #[cfg(test)]
    mod tests {
        use super::{OCCLUSION_STATE_VISIBLE, occlusion_state_is_visible};

        /// AppKit's visible bit is the visibility.
        #[test]
        fn appkit_occlusion_reports_the_visible_bit() {
            assert!(occlusion_state_is_visible(OCCLUSION_STATE_VISIBLE));
            assert!(occlusion_state_is_visible(OCCLUSION_STATE_VISIBLE | 1));
            assert!(!occlusion_state_is_visible(0));
            assert!(!occlusion_state_is_visible(1 << 3));
        }
    }
}

#[cfg(any(target_os = "ios", test))]
pub(crate) mod screen_edges {
    //! The screen edges a set of system-gesture exclusion regions claims, for an OS that
    //! defers its edge gestures per edge rather than per rectangle (UIKit's
    //! `preferredScreenEdgesDeferringSystemGestures`).

    use std::cell::RefCell;

    use flui_foundation::geometry::{DevicePixelRatio, Size};
    use flui_platform::input::regions::{DeviceInputRegion, InputRegion, InputRegionKind};

    use crate::input::regions::ProjectedInputRegions;

    /// The window edges whose system gestures the application asks the OS to defer.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
    pub(crate) struct DeferredEdges {
        /// The top edge.
        pub(crate) top: bool,
        /// The left edge.
        pub(crate) left: bool,
        /// The bottom edge.
        pub(crate) bottom: bool,
        /// The right edge.
        pub(crate) right: bool,
    }

    impl DeferredEdges {
        /// The edges that `regions` (device pixels) reach in a window `window` device pixels
        /// in size: a system-gesture exclusion region touching or crossing an edge defers that
        /// edge's gestures. Regions of other kinds, and regions clear of every edge, defer
        /// nothing; an OS without per-rectangle exclusion cannot honour them.
        #[must_use]
        pub(crate) fn of(regions: &[DeviceInputRegion], window: Size<i32>) -> Self {
            regions
                .iter()
                .filter(|region| region.kind() == InputRegionKind::SystemGestureExclusion)
                .fold(Self::default(), |edges, region| {
                    let rect = region.rect();
                    Self {
                        top: edges.top || rect.top() <= 0,
                        left: edges.left || rect.left() <= 0,
                        bottom: edges.bottom || rect.bottom() >= window.height,
                        right: edges.right || rect.right() >= window.width,
                    }
                })
        }
    }

    /// The exclusion regions a window was last given, and the edges they
    /// reach in it.
    #[derive(Debug, Default)]
    pub(crate) struct EdgeDeferral {
        projection: ProjectedInputRegions,
        edges: DeferredEdges,
    }

    impl EdgeDeferral {
        /// The edges the window defers.
        pub(crate) const fn edges(&self) -> DeferredEdges {
            self.edges
        }

        /// Take `regions` in a window of `size` points at `scale`: the edges
        /// to defer from now on where they changed. The size alone changes
        /// them too: a region a rotation left where it was may reach another
        /// edge, or none. `cell` is not borrowed while a dropped region is
        /// reported ([`ProjectedInputRegions::update_in`]).
        pub(crate) fn update_in(
            cell: &RefCell<Self>,
            regions: &[InputRegion],
            scale: DevicePixelRatio,
            size: Size<f64>,
        ) -> Option<DeferredEdges> {
            let _ = ProjectedInputRegions::update_in(
                cell,
                |state| &mut state.projection,
                regions,
                scale,
                None,
            );
            let window = Size::new(
                scale.to_device(size.width).round() as i32,
                scale.to_device(size.height).round() as i32,
            );
            let mut state = cell.borrow_mut();
            let edges = DeferredEdges::of(state.projection.sent(), window);
            (std::mem::replace(&mut state.edges, edges) != edges).then_some(edges)
        }
    }

    #[cfg(test)]
    mod tests {
        use flui_foundation::geometry::{DevicePoint, DeviceRect, Rect};

        use super::*;

        const EXCLUSION: InputRegionKind = InputRegionKind::SystemGestureExclusion;

        fn device(left: i32, top: i32, right: i32, bottom: i32) -> DeviceInputRegion {
            DeviceInputRegion::new(
                EXCLUSION,
                DeviceRect::from_min_max(
                    DevicePoint::new(left, top),
                    DevicePoint::new(right, bottom),
                ),
            )
        }

        #[test]
        fn an_exclusion_region_defers_the_edges_it_reaches() {
            let window = Size::new(100, 200);
            let edges = |regions: &[DeviceInputRegion]| DeferredEdges::of(regions, window);
            assert_eq!(edges(&[]), DeferredEdges::default());
            assert_eq!(
                edges(&[device(10, 10, 90, 190)]),
                DeferredEdges::default(),
                "clear of every edge"
            );
            assert_eq!(
                edges(&[device(0, 50, 20, 150)]),
                DeferredEdges {
                    left: true,
                    ..DeferredEdges::default()
                }
            );
            assert_eq!(
                edges(&[device(80, 180, 100, 200), device(0, 0, 100, 10)]),
                DeferredEdges {
                    top: true,
                    left: true,
                    bottom: true,
                    right: true,
                }
            );
        }

        /// A region that stays where it is while the window turns defers the
        /// edges it reaches in the new size, and an unchanged window is told
        /// nothing.
        #[test]
        fn a_turned_window_defers_the_edges_its_regions_reach_now() {
            let cell = RefCell::new(EdgeDeferral::default());
            let scale = DevicePixelRatio::try_new(2.0).expect("a ratio");
            let strip = [InputRegion::new(
                EXCLUSION,
                Rect::from_xywh(0.0, 100.0, 400.0, 40.0),
            )];
            let update = |width, height| {
                EdgeDeferral::update_in(&cell, &strip, scale, Size::new(width, height))
            };
            let left = DeferredEdges {
                left: true,
                ..DeferredEdges::default()
            };
            let both = DeferredEdges {
                right: true,
                ..left
            };
            assert_eq!(update(400.0, 800.0), Some(both));
            assert_eq!(update(400.0, 800.0), None);
            assert_eq!(update(800.0, 400.0), Some(left));
            assert_eq!(cell.borrow().edges(), left);
        }
    }
}
