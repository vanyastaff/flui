//! A window's place carried from one run to the next, the way an application
//! with `AppConfig::restore_placement` carries it: read from the window's
//! last snapshot, stored as bytes, and fitted to the displays the next run
//! finds before its window opens. The test of each desktop host opens the
//! first window and the second.

use flui_foundation::geometry::{Point, Size};
use flui_native::Platform;
use flui_platform::{
    NormalGeometry, WindowExtent, WindowOptions, WindowPlacement, WindowPosition, WindowState,
};

/// How far a rectangle may land from the one it was, in logical pixels: the
/// window system rounds to its device pixels.
const ROUNDING: f64 = 1.0;

/// The window of the first run: a size, and where the platform places its
/// windows, a place that is neither the window system's own choice nor a corner,
/// on the primary display or, where the window system names none, the first.
pub(crate) fn first_run(platform: &dyn Platform) -> WindowOptions {
    let options = WindowOptions::default()
        .title("the last run")
        .size(WindowExtent::try_new(Size::new(420.0, 300.0)).expect("an extent"));
    if !platform
        .window_capabilities()
        .places_at_open()
        .is_available()
    {
        return options;
    }
    let displays = platform.display_snapshot().expect("the displays");
    let display = displays
        .primary()
        .or_else(|| displays.displays().first())
        .expect("a display")
        .id;
    options.position(Some(
        WindowPosition::try_new(display, Point::new(130.0, 110.0)).expect("a position"),
    ))
}

/// The place of the window of `platform` that closed in `state`, as an
/// application stores it.
pub(crate) fn remember(platform: &dyn Platform, state: &WindowState) -> Vec<u8> {
    let displays = platform.display_snapshot().expect("the displays");
    WindowPlacement::from_state(state, &displays, false)
        .expect("a window with an area has a place")
        .to_bytes()
}

/// The options that open the window of `stored` on `platform`, the next
/// run's own: the ids of its displays are not those of the last.
pub(crate) fn next_run(platform: &dyn Platform, stored: &[u8]) -> WindowOptions {
    let displays = platform.display_snapshot().expect("the displays");
    let remembered = WindowPlacement::from_bytes(stored).expect("the bytes a placement wrote");
    let frame = platform.window_frame_inset(remembered.scale);
    let resolved = remembered
        .resolve(&displays, &platform.window_capabilities(), frame)
        .expect("the display it was on holds it");
    WindowOptions::default()
        .title("the next run")
        .size(resolved.size)
        .position(resolved.position())
        .mode(resolved.mode)
}

/// Where a window is, in terms another run understands: an id of a display
/// means nothing in it, its persistent key does.
#[derive(Debug)]
pub(crate) struct Place {
    /// The content size.
    size: Size<f64>,
    /// The position on its display and that display's key, where the window
    /// system tells a window's position.
    at: Option<(Point<f64>, Option<String>)>,
}

impl Place {
    /// The place in normal mode of the window of `platform` that published
    /// `state`: where it is, or what it returns to from another mode.
    pub(crate) fn of(platform: &dyn Platform, state: &WindowState) -> Self {
        let geometry = state
            .normal_geometry
            .unwrap_or_else(|| NormalGeometry::new(state.outer, state.content_size));
        let at = geometry.position().map(|position| {
            let displays = platform.display_snapshot().expect("the displays");
            let display = displays
                .get(position.display())
                .expect("a window's position names a display of its platform");
            (position.at(), display.persistent_key.clone())
        });
        Self {
            size: geometry.content_size().get(),
            at,
        }
    }

    /// Panics unless this place is the place `was`.
    #[track_caller]
    pub(crate) fn assert_same(&self, was: &Self, when: &str) {
        let near = |now: f64, was: f64| (now - was).abs() <= ROUNDING;
        let same_spot = match (&self.at, &was.at) {
            (Some((now, on)), Some((was, was_on))) => {
                near(now.x, was.x) && near(now.y, was.y) && on == was_on
            }
            (None, None) => true,
            _ => false,
        };
        assert!(
            same_spot
                && near(self.size.width, was.size.width)
                && near(self.size.height, was.size.height),
            "{when}: {self:?}, was {was:?}"
        );
    }
}
