//! The surface a popup is drawn on, as its host hands it to the renderer (ADR-0536 §5).

use std::fmt;
use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, DeviceSize, Point};

use crate::SurfaceTarget;

/// What a renderer needs to draw the page of a popup on the popup's own surface.
#[derive(Clone)]
#[non_exhaustive]
pub struct PopupSurface {
    /// What its swap chain is made over, as a window's is over
    /// [`PlatformWindow::surface_target`](crate::PlatformWindow::surface_target).
    pub target: Arc<dyn SurfaceTarget>,
    /// Its size, the shadow around the page counted in.
    pub size: DeviceSize,
    /// How many of its pixels a logical one of the page takes: the scale of the popup's window.
    pub scale: DevicePixelRatio,
    /// Where on it the page's corner lies, in logical pixels: past the room for the shadow.
    pub corner: Point<f64>,
}

impl PopupSurface {
    /// A surface of `size` over `target`, drawn at `scale`, whose corner is the page's.
    #[must_use]
    pub fn new(target: Arc<dyn SurfaceTarget>, size: DeviceSize, scale: DevicePixelRatio) -> Self {
        Self {
            target,
            size,
            scale,
            corner: Point::new(0.0, 0.0),
        }
    }

    /// With the page's corner at `corner`, in logical pixels.
    #[must_use]
    pub fn corner(mut self, corner: Point<f64>) -> Self {
        self.corner = corner;
        self
    }
}

impl fmt::Debug for PopupSurface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PopupSurface")
            .field("size", &self.size)
            .field("scale", &self.scale)
            .field("corner", &self.corner)
            .finish_non_exhaustive()
    }
}

/// Which way the surface of a popup changes, as
/// [`WindowHandler::popup_surface_changed`](crate::WindowHandler::popup_surface_changed) reports
/// it.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a surface is there or it goes; a renderer matches both"
)]
pub enum PopupSurfaceChange {
    /// The popup has this surface: its first, or the one it had at another size, scale or corner.
    Shown(PopupSurface),
    /// The surface is about to become invalid: a renderer lets go of it before the call returns,
    /// since the host destroys the native one right after.
    Release,
}
