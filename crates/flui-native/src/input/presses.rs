//! The presses made last, of a pointer and of a key, each with what its window system knows it by:
//! a serial of a Wayland seat, or a time of the X server. A menu grabs by the press that opened it
//! (ADR-0536 §8).

use std::collections::VecDeque;

use flui_foundation::PressId;
use flui_platform::input::keyboard::KeyEvent;
#[cfg(target_os = "linux")]
use flui_platform::{PlatformInput, input::pointer::PointerEvent};

/// The presses kept: those held, and those that ended just now, since a menu opens as a click
/// ends. A press older than this many opens a popup that grabs nothing.
const KEPT: usize = 32;

#[derive(Debug)]
struct Kept<N> {
    press: PressId,
    /// The key pressed, by the host's own number of it; `None` for a press of a pointer.
    key: Option<u32>,
    named: N,
}

/// The newest presses, the oldest first, each with its `N`.
#[derive(Debug)]
pub struct Presses<N> {
    kept: VecDeque<Kept<N>>,
}

impl<N> Default for Presses<N> {
    fn default() -> Self {
        Self {
            kept: VecDeque::new(),
        }
    }
}

impl<N: Copy> Presses<N> {
    fn keep(&mut self, kept: Kept<N>) {
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back(kept);
    }

    /// The press `press` of `key` is `named` to the window system.
    pub fn name_key(&mut self, key: u32, press: PressId, named: N) {
        self.keep(Kept {
            press,
            key: Some(key),
            named,
        });
    }

    /// `event` of `key`, as part of its newest press `by` that keyboard.
    pub fn of_key(&self, key: u32, by: impl Fn(&N) -> bool, event: KeyEvent) -> KeyEvent {
        let mut newest = self.kept.iter().rev();
        match newest.find(|kept| kept.key == Some(key) && by(&kept.named)) {
            Some(kept) => event.with_press(kept.press),
            None => event,
        }
    }

    /// The press that begins in `inputs` is `named` to the window system. A further button of it
    /// changes nothing: it is the same press.
    #[cfg(target_os = "linux")]
    pub fn name<'a>(&mut self, inputs: impl IntoIterator<Item = &'a PlatformInput>, named: N) {
        let press = inputs.into_iter().find_map(|input| match input {
            PlatformInput::Pointer(PointerEvent::Down(down)) => down.press(),
            _ => None,
        });
        if let Some(press) = press {
            self.keep(Kept {
                press,
                key: None,
                named,
            });
        }
    }

    /// What the window system knows `press` by, while it is one of the newest.
    #[cfg(target_os = "linux")]
    pub fn named(&self, press: PressId) -> Option<N> {
        let mut kept = self.kept.iter();
        kept.find(|kept| kept.press == press).map(|kept| kept.named)
    }

    /// Forget each press that is not `kept`: the device it was made on went.
    #[cfg(target_os = "linux")]
    pub fn retain(&mut self, mut kept: impl FnMut(&N) -> bool) {
        self.kept.retain(|press| kept(&press.named));
    }
}
