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

/// The inputs of `routed`, wherever they go.
pub(super) fn inputs(routed: &[InputRoute]) -> impl Iterator<Item = &PlatformInput> {
    routed.iter().map(|routed| match routed {
        InputRoute::To(_, input) | InputRoute::Everywhere(input) => input,
    })
}
