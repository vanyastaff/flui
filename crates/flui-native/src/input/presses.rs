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
    not(x11_host),
    allow(dead_code, reason = "an input method answers for its keys on X11")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PressReport {
    Nothing,
    Down,
    All,
}

#[derive(Debug, Clone, Copy)]
struct PressedKey {
    /// The host's own number of it.
    code: u32,
    /// The key went up or down again, or the focus left it: what comes of it next is of no such press.
    ended: bool,
    press_report: PressReport,
}

#[derive(Debug)]
struct TrackedPress<N> {
    press: PressId,
    /// The key pressed; `None` for a press of a pointer.
    key: Option<PressedKey>,
    named: N,
}

/// The newest presses, the oldest first, each with its `N`.
#[derive(Debug)]
pub struct Presses<N> {
    kept: VecDeque<TrackedPress<N>>,
}

impl<N> Default for Presses<N> {
    fn default() -> Self {
        Self {
            kept: VecDeque::new(),
        }
    }
}

impl<N> TrackedPress<N> {
    fn is_of(&self, key: u32) -> bool {
        self.key.is_some_and(|held| held.code == key)
    }
}

impl<N: Copy> Presses<N> {
    /// Keep `new`, and no more than [`KEPT`] of its kind: typing forgets no button that is held.
    fn keep(&mut self, new: TrackedPress<N>) {
        let of_its_kind = |kept: &TrackedPress<N>| kept.key.is_some() == new.key.is_some();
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
        let of_it = |kept: &TrackedPress<N>| kept.is_of(key) && by(&kept.named);
        if event.state == KeyState::Down(KeyPress::First) {
            // What follows is of no press before it, whether or not this one has a name.
            for kept in self.kept.iter_mut().filter(|kept| of_it(kept)) {
                if let Some(held) = &mut kept.key {
                    held.ended = true;
                }
            }
            let Some(press) = minted() else {
                return event;
            };
            self.keep(TrackedPress {
                press,
                key: Some(PressedKey {
                    code: key,
                    ended: false,
                    press_report: PressReport::Nothing,
                }),
                named,
            });
            return event.with_press(press);
        }
        let mut newest = self.kept.iter_mut().rev();
        let Some(TrackedPress {
            press,
            key: Some(held),
            named: known,
        }) = newest.find(|kept| of_it(kept) && kept.key.is_some_and(|held| !held.ended))
        else {
            // A key that went down in another window, or that ended here already.
            return event;
        };
        if event.state == KeyState::Up {
            held.ended = true;
            *known = named;
        }
        event.with_press(*press)
    }

    /// The focus leaves the keys `by` chooses. What comes of them next, let go here or elsewhere, is of
    /// no press the window hears of any more.
    pub fn keyboard_left(&mut self, by: impl Fn(&N) -> bool) {
        for kept in self.kept.iter_mut().filter(|kept| by(&kept.named)) {
            if let Some(held) = &mut kept.key {
                held.ended = true;
            }
        }
    }

    /// `key` was let go where the window heard nothing of it: what comes of it next is of no press
    /// before.
    #[cfg_attr(
        not(x11_host),
        allow(dead_code, reason = "an X11 grab takes the keyboard without the focus")
    )]
    pub fn key_let_go(&mut self, key: u32) {
        for kept in self.kept.iter_mut().filter(|kept| kept.is_of(key)) {
            if let Some(held) = &mut kept.key {
                held.ended = true;
            }
        }
    }

    /// The window is told `event`, a key no input method kept.
    #[cfg_attr(
        not(x11_host),
        allow(dead_code, reason = "an input method answers for its keys on X11")
    )]
    pub fn told(&mut self, event: &KeyEvent) {
        let mut kept = self.kept.iter_mut();
        if let Some(TrackedPress {
            key: Some(PressedKey { press_report, .. }),
            ..
        }) = kept.find(|kept| Some(kept.press) == event.press())
        {
            *press_report = if event.state == KeyState::Up {
                PressReport::All
            } else {
                PressReport::Down
            };
        }
    }

    /// `event` of `key`, which an input method gives back to the window, with the press it kept until
    /// now; with none where the input method made the key up. A key-down of a press that a button
    /// followed is taken for one made up: the X server refuses a grab older than the button's.
    #[cfg_attr(
        not(x11_host),
        allow(dead_code, reason = "an input method answers for its keys on X11")
    )]
    pub fn given_back(&mut self, key: u32, event: KeyEvent) -> KeyEvent {
        let down = event.state != KeyState::Up;
        let (from, to) = if down {
            (PressReport::Nothing, PressReport::Down)
        } else {
            (PressReport::Down, PressReport::All)
        };
        let mut newest = self.kept.iter_mut().rev();
        match newest.find(|kept| kept.is_of(key) || (down && kept.key.is_none())) {
            Some(TrackedPress {
                press,
                key: Some(PressedKey { press_report, .. }),
                ..
            }) if *press_report == from => {
                *press_report = to;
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
            self.keep(TrackedPress {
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
    /// ```diff
    /// src/input/presses.rs
    /// -            }) if *press_report == from => {
    /// +            }) if true => {
    /// ```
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
    /// ```diff
    /// src/input/presses.rs
    /// -        match newest.find(|kept| kept.is_of(key) || (down && kept.key.is_none())) {
    /// +        match newest.find(|kept| kept.is_of(key)) {
    /// ```
    #[test]
    fn a_key_made_up_after_a_click_is_of_no_press() {
        let (mint, mut presses) = (IdMint::new(), Presses::default());
        change(&mut presses, &mint, DOWN, 1);
        change(&mut presses, &mint, KeyState::Up, 2);
        presses.name([&button(mint.next().expect("fresh mint"))], 3);
        assert_eq!(presses.given_back(38, key(DOWN)).press(), None);
    }

    /// A key let go in this window that went down in another one, a press of it here having ended.
    /// Red-check: look for the newest press of the key, ended or not.
    /// ```diff
    /// src/input/presses.rs
    /// -        }) = newest.find(|kept| of_it(kept) && kept.key.is_some_and(|held| !held.ended))
    /// +        }) = newest.find(|kept| of_it(kept))
    /// ```
    #[test]
    fn a_release_of_a_key_pressed_elsewhere_is_of_no_press() {
        let (mint, mut presses) = (IdMint::new(), Presses::default());
        let down = presses.of_key(38, key(DOWN), 1, |_| true, || mint.next().ok());
        let press = down.press().expect("minted");
        // A key-down whose release never came ends as the key goes down again.
        change(&mut presses, &mint, DOWN, 2);
        change(&mut presses, &mint, KeyState::Up, 3);
        for state in [KeyState::Up, KeyState::Down(KeyPress::AutoRepeat)] {
            let stray = presses.of_key(38, key(state), 4, |_| true, || None);
            assert_eq!(stray.press(), None, "{state:?}");
        }
        assert_eq!(presses.named(press), Some(1), "as it was reported");

        let down = presses.of_key(38, key(DOWN), 5, |_| true, || mint.next().ok());
        presses.keyboard_left(|_| true);
        let up = presses.of_key(38, key(KeyState::Up), 6, |_| true, || None);
        assert_eq!(up.press(), None, "the focus left the key");
        assert_eq!(presses.named(down.press().expect("minted")), Some(5));
    }

    /// A press with no name of its own ends the one of its key before it, which stays the name of
    /// what it opened. Red-check: forget the older press as `of_key` finds none to mint.
    /// ```diff
    /// src/input/presses.rs
    ///              let Some(press) = minted() else {
    /// +                self.kept.retain(|kept| !of_it(kept));
    /// ```
    #[test]
    fn a_press_of_no_name_ends_the_one_before_it() {
        let (mint, mut presses) = (IdMint::new(), Presses::default());
        let down = presses.of_key(38, key(DOWN), 1, |_| true, || mint.next().ok());
        let nameless = presses.of_key(38, key(DOWN), 2, |_| true, || None);
        assert_eq!(nameless.press(), None);
        let up = presses.of_key(38, key(KeyState::Up), 3, |_| true, || None);
        assert_eq!(up.press(), None, "it is of the press without a name");
        assert_eq!(presses.named(down.press().expect("minted")), Some(1));
    }

    /// Red-check: keep keys and buttons in one count.
    /// ```diff
    /// src/input/presses.rs
    /// -        let of_its_kind = |kept: &TrackedPress<N>| kept.key.is_some() == new.key.is_some();
    /// +        let of_its_kind = |_: &TrackedPress<N>| true;
    /// ```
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
