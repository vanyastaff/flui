//! Which part of a version a surface shows.

use flui_foundation::PopupId;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point};

/// The surface a [`Scene`](super::Scene) is drawn on, which says what of its version it shows.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) enum SceneView {
    /// The window: the version from its root, without the pages of its popups.
    #[default]
    Window,
    Popup(PopupView),
}

/// The surface of a popup: the page alone, whatever clips, fades or moves the layers above it
/// (ADR-0536 §5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupView {
    popup: PopupId,
    scale: DevicePixelRatio,
    corner: Point<f64>,
}

impl PopupView {
    /// The page of `popup` at `scale` device pixels to a logical one, its corner at the surface's.
    #[must_use]
    pub const fn new(popup: PopupId, scale: DevicePixelRatio) -> Self {
        Self {
            popup,
            scale,
            corner: Point::new(0.0, 0.0),
        }
    }

    /// With the page's corner at `corner` of the surface, in logical pixels: a surface with room
    /// for the page's shadow starts before the page.
    ///
    /// One that is not finite is no place, and leaves the corner where it was.
    #[must_use]
    pub const fn corner(mut self, corner: Point<f64>) -> Self {
        if corner.x.is_finite() && corner.y.is_finite() {
            self.corner = corner;
        }
        self
    }

    /// The popup whose page is shown.
    #[must_use]
    pub const fn popup(&self) -> PopupId {
        self.popup
    }

    /// Takes a point of the space the page is laid out in, where its corner is `page`, to a device
    /// pixel of the surface.
    #[must_use]
    pub fn to_surface(&self, page: Point<f64>) -> Matrix4 {
        let scale = self.scale.get();
        let to_corner = self.corner - page;
        Matrix4::scaling(scale, scale, 1.0) * Matrix4::translation(to_corner.x, to_corner.y, 0.0)
    }

    /// Takes a device pixel of the page, counted from the page's corner, to one of the surface.
    #[must_use]
    pub fn page_to_surface(&self) -> Matrix4 {
        let corner = self.to_surface(Point::new(0.0, 0.0));
        let (left, top, _) = corner.translation_component();
        Matrix4::translation(left, top, 0.0)
    }
}
