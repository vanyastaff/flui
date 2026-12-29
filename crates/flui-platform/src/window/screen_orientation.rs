//! How a window asks the screen of a phone to be held ([`ScreenOrientation`]).

/// Which way up the screen is held while a window asks for it
/// ([`WindowCommand::HoldOrientation`](crate::WindowCommand::HoldOrientation)).
///
/// One value and no set of sides: the systems take one word out of a list,
/// which has none for most sets (ADR-0567 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a screen is held upright, on its side, or as it is"
)]
pub enum ScreenOrientation {
    /// Taller than wide, the right way up.
    Portrait,
    /// Wider than tall, whichever of its sides is up.
    Landscape,
    /// As it is when the window asks, however the device is turned: a game
    /// steered by tilting it.
    Current,
}
