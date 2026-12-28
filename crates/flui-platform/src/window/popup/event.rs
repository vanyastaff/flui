//! What a window says of its popups (ADR-0536 §4, §9).

use flui_foundation::geometry::Rect;

use super::{PlacementSide, PopupGeneration};

/// What became of a popup a window shows
/// ([`WindowHandler::popup`](crate::WindowHandler::popup)).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum PopupEvent {
    /// The window system placed the popup, where it places popups itself
    /// ([`PopupArea::Compositor`](super::PopupArea::Compositor)).
    Placed {
        /// The newest request it answers: an answer to an older one than the
        /// popup's last is out of date.
        generation: PopupGeneration,
        /// The page's rectangle, in the logical pixels of the window's
        /// content.
        rect: Rect,
        /// The side of the anchor the page is on.
        side: PlacementSide,
    },
    /// The popup left the screen, and its window shows it no more.
    Dismissed(PopupDismissal),
}

/// Why a popup left the screen with nobody closing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PopupDismissal {
    /// The user pressed in another window of the application, outside every one of them, or on the
    /// system's frame of the popup's window.
    PressOutside,
    /// The window moved, was resized, was hidden or minimized, or the monitor
    /// under the popup is gone.
    WindowChanged,
    /// The window system took it away for a reason of its own, or refused to
    /// show it.
    System,
}
