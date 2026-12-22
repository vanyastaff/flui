//! Where an X11 window returns to from another mode, which the server does
//! not keep: the window manager knows it and tells nobody.

use flui_foundation::geometry::Size;
use flui_platform::{NormalGeometry, WindowExtent, WindowGeometry};

/// The outer rectangle and the content size the window had the last time it
/// was read in normal mode, with the size and the position asked for since.
///
/// A window manager answers a request in its own time, so the reads between
/// the request and the answer are of the window before it: a window resized
/// and maximized in one turn would otherwise return to the size it had
/// before both. ICCCM 4.1.5 has the window manager answer every request with
/// a `ConfigureNotify`, sent by itself when it changed nothing, which ends
/// the wait whatever it decided.
#[derive(Debug, Default)]
pub(super) struct NormalPlace {
    geometry: Option<NormalGeometry>,
    unanswered: bool,
}

impl NormalPlace {
    /// The place a window opens to return to: `None` for one that opens in
    /// normal mode, whose first read tells it.
    pub(super) const fn new(geometry: Option<NormalGeometry>) -> Self {
        Self {
            geometry,
            unanswered: false,
        }
    }

    pub(super) const fn geometry(&self) -> Option<NormalGeometry> {
        self.geometry
    }

    /// The window was read in normal mode, settled there, at `now`.
    pub(super) const fn read(&mut self, now: NormalGeometry) {
        if !self.unanswered {
            self.geometry = Some(now);
        }
    }

    /// The window manager was asked for what `asked` makes of the geometry.
    pub(super) fn ask(&mut self, asked: impl FnOnce(NormalGeometry) -> NormalGeometry) {
        if let Some(geometry) = self.geometry {
            self.geometry = Some(asked(geometry));
            self.unanswered = true;
        }
    }

    /// A `ConfigureNotify` came: what is read from now on is the answer.
    pub(super) const fn answered(&mut self) {
        self.unanswered = false;
    }
}

/// `normal` with a content area of `content` inside the frame it has.
pub(super) fn resized(normal: NormalGeometry, content: WindowExtent) -> NormalGeometry {
    let (outer, was) = (normal.outer().size(), normal.content_size().get());
    let grown = Size::new(
        content.width() + (outer.width - was.width),
        content.height() + (outer.height - was.height),
    );
    match WindowGeometry::try_new(normal.position(), grown) {
        Ok(outer) => NormalGeometry::new(outer, content),
        // The two rectangles were read apart and describe no frame.
        Err(_) => NormalGeometry::new(
            WindowGeometry::unplaced(content).at(normal.position()),
            content,
        ),
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Point;
    use flui_platform::{DisplayKey, DisplayRegistry, WindowPosition};

    use super::*;

    fn extent(width: f64, height: f64) -> WindowExtent {
        WindowExtent::try_new(Size::new(width, height)).expect("an extent")
    }

    /// A window with a frame of 2 by 24 around its content.
    fn framed(at: Option<WindowPosition>, width: f64, height: f64) -> NormalGeometry {
        let outer = WindowGeometry::try_new(at, Size::new(width + 2.0, height + 24.0));
        NormalGeometry::new(outer.expect("a rectangle"), extent(width, height))
    }

    fn corner(x: f64, y: f64) -> WindowPosition {
        let display = DisplayRegistry::new()
            .mint(&DisplayKey::Injected(1))
            .expect("an id");
        WindowPosition::try_new(display, Point::new(x, y)).expect("a point")
    }

    #[test]
    fn a_size_asked_for_stands_until_the_window_manager_answers() {
        let opened = framed(Some(corner(10.0, 20.0)), 400.0, 300.0);
        let mut place = NormalPlace::new(None);
        place.ask(|normal| resized(normal, extent(500.0, 200.0)));
        assert_eq!(place.geometry(), None, "nothing read, nothing to change");
        place.read(opened);
        assert_eq!(place.geometry(), Some(opened));

        place.ask(|normal| resized(normal, extent(500.0, 200.0)));
        let asked = framed(opened.position(), 500.0, 200.0);
        assert_eq!(place.geometry(), Some(asked), "the frame keeps its extent");
        place.read(opened);
        assert_eq!(place.geometry(), Some(asked), "a read before the answer");

        // The window manager held the window to a width of its own.
        place.answered();
        let given = framed(opened.position(), 480.0, 200.0);
        place.read(given);
        assert_eq!(place.geometry(), Some(given));
    }

    #[test]
    fn a_window_that_opens_away_from_normal_mode_returns_to_what_was_asked_of_it() {
        let mut place = NormalPlace::new(Some(framed(None, 400.0, 300.0)));
        let at = corner(30.0, 40.0);
        place.ask(|normal| normal.at(Some(at)));
        place.ask(|normal| resized(normal, extent(640.0, 480.0)));
        assert_eq!(place.geometry(), Some(framed(Some(at), 640.0, 480.0)));
    }
}
