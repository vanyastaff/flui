//! The releases a browser on macOS keeps from its page.

use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};

/// The keys held down in a page of a browser on macOS, where a key let go
/// while Command is held tells the page nothing: `NSApplication` keeps that
/// `keyUp:` for its menus, and no browser hands it on. Without them Command-K
/// leaves K held for good. A browser on iOS is taken for one of these, as
/// Flutter's web engine takes it.
///
/// The page hears Command itself go up, so that is when every key still
/// written here is let go. A key the user holds past Command ends there too,
/// since nothing tells it apart: its own release, once it comes, was told
/// already, and its repeats find no press until it is pressed again.
///
/// Flutter's web engine lets such a key go two seconds after its last press
/// (`keyboard_binding.dart`, `_kKeydownCancelDurationMac`), held or not.
#[derive(Debug, Default)]
pub(crate) struct LostUnderCommand {
    held: Vec<KeyEvent>,
    /// The keys Command let go, whose own release may still come.
    let_go: Vec<KeyEvent>,
}

/// What a key event of the browser means for the window.
#[derive(Debug, PartialEq)]
pub(crate) enum Followed {
    /// It is delivered, after these releases.
    After(Vec<KeyEvent>),
    /// The window was told of this release when Command went up.
    Told,
}

impl LostUnderCommand {
    /// The keys held at once: past it, the oldest is forgotten, so the record
    /// cannot grow with keys whose releases never came.
    const MAX_HELD: usize = 16;

    /// Note `event`, before it is delivered.
    pub(crate) fn follow(&mut self, event: &KeyEvent) -> Followed {
        match event.state {
            KeyState::Down(KeyPress::First) if !is_modifier(&event.key) => {
                take(&mut self.held, event);
                take(&mut self.let_go, event);
                if self.held.len() == Self::MAX_HELD {
                    self.held.remove(0);
                }
                self.held.push(event.clone());
            }
            // The other Command may still be down.
            KeyState::Up
                if event.key == Key::Named(NamedKey::Meta)
                    && !event.modifiers.contains(Modifiers::META) =>
            {
                self.let_go = std::mem::take(&mut self.held);
                let owed = self.let_go.iter().cloned().map(|mut held| {
                    held.state = KeyState::Up;
                    held.modifiers = event.modifiers;
                    held.time = event.time;
                    held
                });
                return Followed::After(owed.collect());
            }
            KeyState::Up => {
                take(&mut self.held, event);
                if take(&mut self.let_go, event) {
                    return Followed::Told;
                }
            }
            KeyState::Down(_) => {}
        }
        Followed::After(Vec::new())
    }

    /// The page's keyboard went elsewhere, and the releases with it.
    pub(crate) fn clear(&mut self) {
        self.held.clear();
        self.let_go.clear();
    }
}

/// Take the key of `event` out of `keys`, and answer whether it was there; one
/// with no code is known by what it means.
fn take(keys: &mut Vec<KeyEvent>, event: &KeyEvent) -> bool {
    let named = event.code != Code::Unidentified;
    let at = keys
        .iter()
        .position(|held| held.code == event.code && (named || held.key == event.key));
    at.map(|at| keys.remove(at)).is_some()
}

/// A modifier's own release comes whatever else is held.
fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::CapsLock
                | NamedKey::Control
                | NamedKey::Fn
                | NamedKey::Meta
                | NamedKey::Shift
        )
    )
}

#[cfg(test)]
mod tests {
    use flui_platform::EventTime;
    use flui_platform::input::keyboard::{
        Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
    };

    use super::{Followed, LostUnderCommand};

    const DOWN: KeyState = KeyState::Down(KeyPress::First);
    const REPEAT: KeyState = KeyState::Down(KeyPress::AutoRepeat);

    fn key(state: KeyState, text: &str, code: Code) -> KeyEvent {
        KeyEvent::new(state, Key::character(text), code, EventTime::from_nanos(1))
    }

    /// Command goes `state`, the other one `held` still or not.
    fn command(state: KeyState, held: bool) -> KeyEvent {
        KeyEvent::new(
            state,
            Key::Named(NamedKey::Meta),
            Code::MetaLeft,
            EventTime::from_nanos(9),
        )
        .with_modifiers(if held {
            Modifiers::META
        } else {
            Modifiers::NONE
        })
    }

    #[test]
    fn command_going_up_lets_go_the_keys_whose_release_never_came() {
        let shift = |state| {
            KeyEvent::new(
                state,
                Key::Named(NamedKey::Shift),
                Code::ShiftLeft,
                EventTime::from_nanos(1),
            )
        };
        let k = key(DOWN, "k", Code::KeyK);
        let unnamed = |state, text| key(state, text, Code::Unidentified);
        for (case, before, let_go) in [
            ("pressed under Command", vec![k.clone()], vec!["k"]),
            (
                "pressed twice",
                vec![k.clone(), k.clone(), key(REPEAT, "k", Code::KeyK)],
                vec!["k"],
            ),
            (
                "released as the layout now reads it",
                vec![k, key(KeyState::Up, "K", Code::KeyK)],
                vec![],
            ),
            (
                "one of two code-less keys released",
                vec![
                    unnamed(DOWN, "x"),
                    unnamed(DOWN, "y"),
                    unnamed(KeyState::Up, "x"),
                ],
                vec!["y"],
            ),
            ("a modifier's release comes", vec![shift(DOWN)], vec![]),
        ] {
            let mut keys = LostUnderCommand::default();
            for event in &before {
                assert_eq!(keys.follow(event), Followed::After(vec![]), "{case}");
            }
            assert_eq!(
                keys.follow(&command(KeyState::Up, true)),
                Followed::After(vec![]),
                "{case}: the other Command is held"
            );
            let Followed::After(ended) = keys.follow(&command(KeyState::Up, false)) else {
                panic!("{case}: Command's own release is delivered");
            };
            let expected: Vec<Key> = let_go.into_iter().map(Key::character).collect();
            let named: Vec<Key> = ended.iter().map(|event| event.key.clone()).collect();
            assert_eq!(named, expected, "{case}");
            for event in ended {
                assert_eq!(event.state, KeyState::Up, "{case}");
                assert_eq!(event.time, EventTime::from_nanos(9), "{case}");
                assert_eq!(event.modifiers, Modifiers::NONE, "{case}");
            }
            assert_eq!(
                keys.follow(&command(KeyState::Up, false)),
                Followed::After(vec![]),
                "{case}"
            );
        }
    }

    #[test]
    fn a_key_held_past_command_is_let_go_once() {
        let mut keys = LostUnderCommand::default();
        let k = |state| key(state, "k", Code::KeyK);
        let nothing_owed = || Followed::After(vec![]);
        keys.follow(&k(DOWN));
        keys.follow(&command(KeyState::Up, false));
        assert_eq!(keys.follow(&k(REPEAT)), nothing_owed());
        assert_eq!(keys.follow(&k(KeyState::Up)), Followed::Told);
        assert_eq!(keys.follow(&k(DOWN)), nothing_owed());
        assert_eq!(keys.follow(&k(KeyState::Up)), nothing_owed(), "a new press");
        // Its release never came, and the next press stands for itself.
        keys.follow(&k(DOWN));
        keys.follow(&command(KeyState::Up, false));
        keys.follow(&k(DOWN));
        assert_eq!(keys.follow(&k(KeyState::Up)), nothing_owed());
    }

    #[test]
    fn the_record_is_bounded_and_ends_with_the_focus() {
        let mut keys = LostUnderCommand::default();
        for at in 0..40 {
            keys.follow(&key(DOWN, &format!("{at}"), Code::Unidentified));
        }
        assert_eq!(keys.held.len(), LostUnderCommand::MAX_HELD);
        keys.clear();
        assert_eq!(
            keys.follow(&command(KeyState::Up, false)),
            Followed::After(vec![])
        );
    }
}
