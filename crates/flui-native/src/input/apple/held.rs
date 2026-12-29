//! The mouse presses held on a view and on the popups of its window, each with the last event of it: a
//! drag of the operating system starts from that event.

#![forbid(unsafe_code)]

use crate::input::assembly::NativeSurface;

/// The held presses, the one heard of last at the end; one for each button. `E` is the host's event.
#[derive(Debug)]
pub(crate) struct HeldPresses<E>(Vec<HeldPress<E>>);

#[derive(Debug)]
struct HeldPress<E> {
    button: isize,
    event: E,
    surface: NativeSurface,
}

// Not derived: a derive would ask for `E: Default`.
impl<E> Default for HeldPresses<E> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<E> HeldPresses<E> {
    /// `event` presses `button` on `surface`, or moves with it held.
    pub(crate) fn pressed(&mut self, button: isize, event: E, surface: NativeSurface) {
        self.released(button);
        self.0.push(HeldPress {
            button,
            event,
            surface,
        });
    }

    /// `button` is let go; the others of a chord stay held.
    pub(crate) fn released(&mut self, button: isize) {
        self.0.retain(|press| press.button != button);
    }

    /// `surface` goes away: no release of a press on it follows.
    pub(crate) fn closed(&mut self, surface: NativeSurface) {
        self.0.retain(|press| press.surface != surface);
    }

    /// The last event of a held press.
    pub(crate) fn last(&self) -> Option<&E> {
        self.0.last().map(|press| &press.event)
    }

    /// Let go of every press: the surfaces they were on.
    pub(crate) fn take(&mut self) -> Vec<NativeSurface> {
        let mut surfaces: Vec<_> = self.0.drain(..).map(|press| press.surface).collect();
        surfaces.dedup();
        surfaces
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: isize = 0;
    const RIGHT: isize = 1;
    const WINDOW: NativeSurface = NativeSurface(0);
    const MENU: NativeSurface = NativeSurface(7);

    #[test]
    fn a_button_let_go_leaves_the_rest_of_its_chord_held() {
        let mut held = HeldPresses::default();
        held.pressed(LEFT, "left down", WINDOW);
        held.pressed(RIGHT, "right down", WINDOW);
        assert_eq!(held.last(), Some(&"right down"));
        held.released(RIGHT);
        assert_eq!(held.last(), Some(&"left down"));
        held.pressed(LEFT, "left dragged", WINDOW);
        assert_eq!(held.last(), Some(&"left dragged"));
        held.released(LEFT);
        assert_eq!(held.last(), None);
    }

    #[test]
    fn a_popup_that_closes_takes_the_press_on_it_alone() {
        let mut held = HeldPresses::default();
        held.pressed(LEFT, "on the menu", MENU);
        held.closed(MENU);
        assert_eq!(held.last(), None);
        held.pressed(LEFT, "on the window", WINDOW);
        held.closed(MENU);
        assert_eq!(held.last(), Some(&"on the window"));
        assert_eq!(held.take(), [WINDOW]);
        assert_eq!(held.last(), None);
    }
}
