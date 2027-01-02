//! What an `xdg_popup.grab` names a press by (ADR-0536 §8).

use flui_platform::PlatformInput;

use super::{InputRoute, SeatKey};

/// A press as the compositor knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedPress {
    /// The seat it was made on.
    pub seat: SeatKey,
    /// The serial of the event that reported it.
    pub serial: u32,
}

/// The inputs of `input_route`, wherever they go.
pub(super) fn inputs(input_routes: &[InputRoute]) -> impl Iterator<Item = &PlatformInput> {
    input_routes.iter().map(|input_route| match input_route {
        InputRoute::To(_, input) | InputRoute::Everywhere(input) => input,
    })
}
