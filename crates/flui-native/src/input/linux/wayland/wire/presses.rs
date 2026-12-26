//! The presses a seat reported last, each with the serial the compositor knows it by: what an
//! `xdg_popup.grab` names (ADR-0536 §8).

use std::collections::VecDeque;

use flui_foundation::PressId;
use flui_platform::PlatformInput;
use flui_platform::input::pointer::PointerEvent;

use super::{Routed, SeatKey};

/// The presses kept: those held, and those that ended just now, since a menu opens as a click
/// ends. A press older than this many opens a popup that grabs nothing.
const KEPT: usize = 32;

/// A press as the compositor knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedPress {
    /// The seat it was made on.
    pub seat: SeatKey,
    /// The serial of the event that reported it.
    pub serial: u32,
}

/// The newest presses, the oldest first.
#[derive(Debug, Default)]
pub(super) struct Presses {
    kept: VecDeque<(PressId, NamedPress)>,
}

impl Presses {
    /// The press that begins in `inputs` is `named` to the compositor. A further button of it changes
    /// nothing: it is the same press.
    pub(super) fn name<'a>(
        &mut self,
        inputs: impl IntoIterator<Item = &'a PlatformInput>,
        named: NamedPress,
    ) {
        let press = inputs.into_iter().find_map(|input| match input {
            PlatformInput::Pointer(PointerEvent::Down(down)) => down.press(),
            _ => None,
        });
        let Some(press) = press else {
            return;
        };
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back((press, named));
    }

    pub(super) fn named(&self, press: PressId) -> Option<NamedPress> {
        let mut kept = self.kept.iter();
        kept.find(|(held, _)| *held == press)
            .map(|(_, named)| *named)
    }

    /// `seat` goes, and what was pressed on it.
    pub(super) fn seat_gone(&mut self, seat: SeatKey) {
        self.kept.retain(|(_, named)| named.seat != seat);
    }
}

/// The inputs of `routed`, wherever they go.
pub(super) fn inputs(routed: &[Routed]) -> impl Iterator<Item = &PlatformInput> {
    routed.iter().map(|routed| match routed {
        Routed::To(_, input) | Routed::Everywhere(input) => input,
    })
}
