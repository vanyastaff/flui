//! The presses made last, of a pointer and of a key, each with what its window system knows it by:
//! a serial of a Wayland seat, or a time of the X server. A menu grabs by the press that opened it
//! (ADR-0536 §8).

use std::collections::VecDeque;

use flui_foundation::PressId;
use flui_platform::input::keyboard::{KeyEvent, KeyPress, KeyState};
use flui_platform::{PlatformInput, input::pointer::PointerEvent};

/// The presses of pointers kept, and as many of keys: those held, and those that ended just now,
/// since a menu opens as a click ends. A press older than this many opens a popup that grabs
/// nothing.
const KEPT: usize = 32;

/// What the window was told of a key an input method may keep to itself.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "an input method answers for its keys on X11")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    Nothing,
    Down,
    All,
}

#[derive(Debug)]
struct Kept<N> {
    press: PressId,
    /// The key pressed, by the host's own number of it; `None` for a press of a pointer.
    key: Option<(u32, Told)>,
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

impl<N> Kept<N> {
    fn is_of(&self, key: u32) -> bool {
        self.key.is_some_and(|(held, _)| held == key)
    }
}

impl<N: Copy> Presses<N> {
    /// Keep `new`, and no more than [`KEPT`] of its kind: typing forgets no button that is held.
    fn keep(&mut self, new: Kept<N>) {
        let of_its_kind = |kept: &Kept<N>| kept.key.is_some() == new.key.is_some();
        if self.kept.iter().filter(|kept| of_its_kind(kept)).count() == KEPT
            && let Some(oldest) = self.kept.iter().position(of_its_kind)
        {
            self.kept.remove(oldest);
        }
        self.kept.push_back(new);
    }

    /// `event` of `key`, which the window system knows as `named`, with the press it is part of: one
    /// that begins with it is `minted`, a repeat and the release are of the newest press of the key
    /// `by` that keyboard. From its release on the press is known by that: a compositor may take the
    /// seat for its newest event alone.
    pub fn of_key(
        &mut self,
        key: u32,
        event: KeyEvent,
        named: N,
        by: impl Fn(&N) -> bool,
        minted: impl FnOnce() -> Option<PressId>,
    ) -> KeyEvent {
        if event.state == KeyState::Down(KeyPress::First) {
            let Some(press) = minted() else {
                // What follows is of no press before it either.
                self.kept
                    .retain(|kept| !(kept.is_of(key) && by(&kept.named)));
                return event;
            };
            self.keep(Kept {
                press,
                key: Some((key, Told::Nothing)),
                named,
            });
            return event.with_press(press);
        }
        let mut newest = self.kept.iter_mut().rev();
        let Some(kept) = newest.find(|kept| kept.is_of(key) && by(&kept.named)) else {
            return event;
        };
        if event.state == KeyState::Up {
            kept.named = named;
        }
        event.with_press(kept.press)
    }

    /// The window is told `event`, a key no input method kept.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "an input method answers for its keys on X11")
    )]
    pub fn told(&mut self, event: &KeyEvent) {
        let mut kept = self.kept.iter_mut();
        if let Some(Kept {
            key: Some((_, told)),
            ..
        }) = kept.find(|kept| Some(kept.press) == event.press())
        {
            *told = if event.state == KeyState::Up {
                Told::All
            } else {
                Told::Down
            };
        }
    }

    /// `event` of `key`, which an input method gives back to the window, with the press it kept until
    /// now; with none where the input method made the key up. A key-down of a press that a button
    /// followed is taken for one made up: the X server refuses a grab older than the button's.
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "an input method answers for its keys on X11")
    )]
    pub fn given_back(&mut self, key: u32, event: KeyEvent) -> KeyEvent {
        let down = event.state != KeyState::Up;
        let (from, to) = if down {
            (Told::Nothing, Told::Down)
        } else {
            (Told::Down, Told::All)
        };
        let mut newest = self.kept.iter_mut().rev();
        match newest.find(|kept| kept.is_of(key) || (down && kept.key.is_none())) {
            Some(Kept {
                press,
                key: Some((_, told)),
                ..
            }) if *told == from => {
                *told = to;
                event.with_press(*press)
            }
            _ => event,
        }
    }

    /// The press that begins in `inputs` is `named` to the window system. A further button of it
    /// changes nothing: it is the same press.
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
    pub fn named(&self, press: PressId) -> Option<N> {
        let mut kept = self.kept.iter();
        kept.find(|kept| kept.press == press).map(|kept| kept.named)
    }

    /// Forget each press that is not `kept`: the device it was made on went.
    pub fn retain(&mut self, mut kept: impl FnMut(&N) -> bool) {
        self.kept.retain(|press| kept(&press.named));
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Point;
    use flui_foundation::{IdMint, PressId};
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState};
    use flui_platform::input::pointer::{
        PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerPosition,
        PointerPress, PointerSample, PointerSource,
    };
    use flui_platform::{EventTime, PlatformInput};

    use super::{KEPT, Presses};

    const DOWN: KeyState = KeyState::Down(KeyPress::First);

    fn key(state: KeyState) -> KeyEvent {
        let at = EventTime::from_nanos(0);
        KeyEvent::new(state, Key::character("a"), Code::KeyA, at)
    }

    /// `state` of the key 38, known as `named`.
    fn change(presses: &mut Presses<u32>, mint: &IdMint<PressId>, state: KeyState, named: u32) {
        let _event = presses.of_key(38, key(state), named, |_| true, || mint.next().ok());
    }

    /// Red-check: give each key back with the newest press of its code.
    #[test]
    fn a_key_an_input_method_makes_up_is_of_no_press() {
        let (mint, mut presses) = (IdMint::new(), Presses::default());
        change(&mut presses, &mint, DOWN, 1);
        let down = presses.given_back(38, key(DOWN)).press();
        assert!(down.is_some(), "the key it was asked about");
        change(&mut presses, &mint, KeyState::Up, 2);
        assert_eq!(presses.given_back(38, key(KeyState::Up)).press(), down);
        for state in [DOWN, KeyState::Up] {
            assert_eq!(presses.given_back(38, key(state)).press(), None);
        }

        let down = presses.of_key(38, key(DOWN), 3, |_| true, || mint.next().ok());
        presses.told(&down);
        assert_eq!(
            presses.given_back(38, key(DOWN)).press(),
            None,
            "the window heard it already"
        );
    }

    fn button(press: PressId) -> PlatformInput {
        let mouse = PointerSource::new(
            PointerId::try_from(1_u64).expect("nonzero"),
            PointerKind::Mouse,
        );
        let at = PointerPosition::try_new(Point::new(1.0, 1.0)).expect("finite");
        let at = PointerSample::new(EventTime::from_nanos(0), at);
        let (primary, none) = (PointerButton::PRIMARY, PointerButtons::NONE);
        let button = PointerPress::new(mouse, primary, none, at).with_press(press);
        PlatformInput::Pointer(PointerEvent::Down(button))
    }

    /// An input method that kept both ends of a key makes one up after a click. Red-check: look past
    /// the button in `given_back`.
    #[test]
    fn a_key_made_up_after_a_click_is_of_no_press() {
        let (mint, mut presses) = (IdMint::new(), Presses::default());
        change(&mut presses, &mint, DOWN, 1);
        change(&mut presses, &mint, KeyState::Up, 2);
        presses.name([&button(mint.next().expect("fresh mint"))], 3);
        assert_eq!(presses.given_back(38, key(DOWN)).press(), None);
    }

    /// Red-check: keep keys and buttons in one count.
    #[test]
    fn typing_forgets_no_press_of_a_button() {
        let (mint, mut presses) = (IdMint::new(), Presses::default());
        let press: PressId = mint.next().expect("fresh mint");
        presses.name([&button(press)], 7);
        for named in 0..=u32::try_from(KEPT).expect("small") {
            change(&mut presses, &mint, DOWN, named);
        }
        assert_eq!(presses.named(press), Some(7));
        assert_eq!(presses.kept.len(), KEPT + 1);
    }
}
