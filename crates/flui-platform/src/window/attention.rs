//! What a window that is not in front asks of its user.

/// How a window asks for its user's attention
/// ([`WindowCommand::RequestAttention`](crate::WindowCommand::RequestAttention)).
///
/// The window system shows it in its own way: a taskbar button that flashes, a Dock icon that
/// bounces, a mark in the window list. It ends as the user comes to the window, and asks for no
/// focus; a Wayland compositor its user set to focus a window that asks may give it all the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a window points at itself once or until it is seen; a window system with one way to ask uses it for both"
)]
pub enum Attention {
    /// Something finished or arrived: the window points at itself once, and stays marked where the
    /// window system keeps such a mark.
    Once,
    /// The application cannot go on without its user (a call that rings, an alarm): the window
    /// points at itself until the user comes to it.
    UntilSeen,
}
