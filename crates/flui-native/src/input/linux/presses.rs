//! The presses made last, each with what its window system knows it by: a serial of a Wayland
//! seat, or a time of the X server. A menu grabs by the press that opened it (ADR-0536 §8).

use std::collections::VecDeque;

use flui_foundation::PressId;
use flui_platform::PlatformInput;
use flui_platform::input::pointer::PointerEvent;

/// The presses kept: those held, and those that ended just now, since a menu opens as a click
/// ends. A press older than this many opens a popup that grabs nothing.
const KEPT: usize = 32;

/// The newest presses, the oldest first, each with its `N`.
#[derive(Debug)]
pub struct Presses<N> {
    kept: VecDeque<(PressId, N)>,
}

impl<N> Default for Presses<N> {
    fn default() -> Self {
        Self {
            kept: VecDeque::new(),
        }
    }
}

impl<N: Copy> Presses<N> {
    /// The press that begins in `inputs` is `named` to the window system. A further button of it
    /// changes nothing: it is the same press.
    pub fn name<'a>(&mut self, inputs: impl IntoIterator<Item = &'a PlatformInput>, named: N) {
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

    /// What the window system knows `press` by, while it is one of the newest.
    pub fn named(&self, press: PressId) -> Option<N> {
        let mut kept = self.kept.iter();
        kept.find(|(held, _)| *held == press)
            .map(|(_, named)| *named)
    }

    /// Forget each press that is not `kept`: the device it was made on went.
    pub fn retain(&mut self, mut kept: impl FnMut(&N) -> bool) {
        self.kept.retain(|(_, named)| kept(named));
    }
}
