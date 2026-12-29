//! What a window tells a native view of a user the system does not find it under.

use flui_foundation::geometry::Point;

/// A message of the window system for a view that has no window of its own
/// ([`MountedNativeView::message`](super::MountedNativeView::message)).
///
/// On Windows a native view is a visual, not a window, so the system sends what the user does over
/// it to FLUI's window, which passes it on as it came: `WM_MOUSEMOVE`, the buttons, the wheels,
/// `WM_POINTERDOWN` and its kin, `WM_MOUSELEAVE` as the mouse goes from the view, and
/// `WM_SETCURSOR`. The call is made inside the system's own, so what only answers there
/// (`GetPointerInfo`) does.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct NativeViewMessage {
    /// Which one it is, by the system's number (`WM_MOUSEMOVE`).
    pub number: u32,
    /// Its first argument (`WPARAM`).
    pub wparam: usize,
    /// Its second argument (`LPARAM`): a point in it is on the screen or in FLUI's window, as the
    /// system has it.
    pub lparam: isize,
    /// Where the pointer is in the view, in logical pixels from its top left corner. A press that
    /// began in the view may be outside it. `None` where the system does not tell, and once the
    /// frame on the screen shows the view no more.
    pub position: Option<Point<f64>>,
}

impl NativeViewMessage {
    /// The message `number` with its arguments, for a pointer at `position` of the view.
    #[must_use]
    pub const fn new(
        number: u32,
        wparam: usize,
        lparam: isize,
        position: Option<Point<f64>>,
    ) -> Self {
        Self {
            number,
            wparam,
            lparam,
            position,
        }
    }
}
