//! The releases a browser on macOS keeps from its page.

use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};

/// The keys held down in a page of a browser on macOS or iOS, where a key let
/// go while Command is held tells the page nothing: `NSApplication` keeps that
/// `keyUp:` for its menus, and no browser hands it on. Without them Command-K
/// leaves K held for good.
///
/// The page hears Command itself go up, so that is when every key still
/// written here is let go. A key the user holds past Command ends there too:
/// nothing tells it apart until it repeats, and its own release, which does
/// come, then finds no press.
///
/// Flutter's web engine lets such a key go two seconds after its last press
/// (`keyboard_binding.dart`, `_kKeydownCancelDurationMac`), held or not.
#[derive(Debug, Default)]
pub(crate) struct LostUnderCommand {
    held: Vec<KeyEvent>,
}

impl LostUnderCommand {
    /// The keys held at once: past it, the oldest is forgotten, so the record
    /// cannot grow with keys whose releases never came.
    const MAX_HELD: usize = 16;

    /// Note `event`, and answer the releases owed before it.
    pub(crate) fn follow(&mut self, event: &KeyEvent) -> Vec<KeyEvent> {
        match event.state {
            KeyState::Down(KeyPress::First) if !is_modifier(&event.key) => {
                self.forget(event);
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
                return std::mem::take(&mut self.held)
                    .into_iter()
                    .map(|mut held| {
                        held.state = KeyState::Up;
                        held.modifiers = event.modifiers;
                        held.time = event.time;
                        held
                    })
                    .collect();
            }
            KeyState::Up => self.forget(event),
            KeyState::Down(_) => {}
        }
        Vec::new()
    }

    /// The page's keyboard went elsewhere, and the releases with it.
    pub(crate) fn clear(&mut self) {
        self.held.clear();
    }

    /// `event`'s key is up; one with no code is known by what it means.
    fn forget(&mut self, event: &KeyEvent) {
        let named = event.code != Code::Unidentified;
        self.held
            .retain(|held| held.code != event.code || !named && held.key != event.key);
    }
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

    use super::LostUnderCommand;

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
                assert_eq!(keys.follow(event), [], "{case}");
            }
            assert_eq!(
                keys.follow(&command(KeyState::Up, true)),
                [],
                "{case}: the other Command is held"
            );
            let ended = keys.follow(&command(KeyState::Up, false));
            let expected: Vec<Key> = let_go.into_iter().map(Key::character).collect();
            let named: Vec<Key> = ended.iter().map(|event| event.key.clone()).collect();
            assert_eq!(named, expected, "{case}");
            for event in ended {
                assert_eq!(event.state, KeyState::Up, "{case}");
                assert_eq!(event.time, EventTime::from_nanos(9), "{case}");
                assert_eq!(event.modifiers, Modifiers::NONE, "{case}");
            }
            assert_eq!(keys.follow(&command(KeyState::Up, false)), [], "{case}");
        }
    }

    #[test]
    fn the_record_is_bounded_and_ends_with_the_focus() {
        let mut keys = LostUnderCommand::default();
        for at in 0..40 {
            keys.follow(&key(DOWN, &format!("{at}"), Code::Unidentified));
        }
        assert_eq!(keys.held.len(), LostUnderCommand::MAX_HELD);
        keys.clear();
        assert_eq!(keys.follow(&command(KeyState::Up, false)), []);
    }
}
