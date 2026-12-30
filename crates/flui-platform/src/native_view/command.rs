//! What a window is asked of its native views, and what it reports of them.

use flui_foundation::NativeViewId;
use flui_foundation::geometry::Size;

use super::{NativeViewError, NativeViewSource};

/// A side of a view in the order the keyboard goes through a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "a line of traversal has two ends")]
pub enum FocusSide {
    /// Where the traversal comes to it going forward, by Tab.
    Start,
    /// Where it comes to it going back, by Shift+Tab.
    End,
}

/// A change to the native views of a window
/// ([`WindowCommand::NativeView`](crate::WindowCommand::NativeView)).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum NativeViewCommand {
    /// Make a view. It is not seen before a frame leaves a hole for it. A second request of the
    /// same id is ignored.
    Mount(NativeViewMount),
    /// Take the view away. It goes once no frame on the screen or on its way to it shows it.
    /// Nothing on a window that has no such view.
    Unmount(NativeViewId),
    /// Bring the keyboard to the view, from this side of it.
    Focus(NativeViewId, FocusSide),
    /// Take the keyboard back to the window's own content. Nothing where the view does not have it.
    Unfocus(NativeViewId),
    /// Whether an assistive technology finds what is in the view: it does until told otherwise.
    /// What stands under a modal barrier is still seen and is no longer read.
    ShowToReaders(NativeViewId, bool),
}

/// One request to make a view.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct NativeViewMount {
    /// The view, by an id no other view of the window ever had.
    pub view: NativeViewId,
    /// What makes it.
    pub source: NativeViewSource,
    /// The size it starts with, in logical pixels: the one its layout gave it.
    pub size: Size<f64>,
}

impl NativeViewMount {
    /// A view `view` of `size`, made by `source`.
    #[must_use]
    pub const fn new(view: NativeViewId, source: NativeViewSource, size: Size<f64>) -> Self {
        Self { view, source, size }
    }
}

/// What a window reports of a native view of it
/// ([`WindowHandler::native_view`](crate::WindowHandler::native_view)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeViewEvent {
    /// The view has something to show, so a frame may leave a hole for it.
    Ready,
    /// A presented frame shows the view.
    Placed,
    /// The presented frame shows a view no more that the one before it showed, or the surface can
    /// show none. The keyboard, if the view had it, is with the window again.
    NotPlaced(NotPlaced),
    /// The view was not made, or went down by itself, and the window has none of this id any more.
    Gone(NativeViewError),
    /// The user brought the keyboard to it.
    Focused,
    /// The keyboard went to the window's own content, by a press on it, say, or to another view. It
    /// is not told of what [`NativeViewCommand::Unfocus`] did.
    Unfocused,
    /// The user leaves it by the keyboard, past this side. The window's own content has the
    /// keyboard again.
    Leaves(FocusSide),
}

/// Why a frame does not show a native view ([`NativeViewEvent::NotPlaced`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotPlaced {
    /// The frame leaves no hole for it: it is out of sight, or stands under what no view of the
    /// system can follow (a filter, a shader's mask, a perspective, a popup, a transform its host gives none).
    NotInTheFrame,
    /// The window's surface shows nothing of what is under it.
    OpaqueSurface,
}
