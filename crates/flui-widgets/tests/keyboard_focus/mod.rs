//! Keyboard focus through the default bindings: activation, the focus
//! indicator's input modality, and requests on retired nodes. Each file is one
//! family's rows; `contracts.rs` runs them as `keyboard_focus_contracts`.

pub(crate) mod activation;
pub(crate) mod list;
pub(crate) mod modality;
pub(crate) mod requests;
pub(crate) mod routes;

use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};
use flui_testing::scenario::Tester;

/// One key event, as a platform delivers it.
pub(crate) fn key(state: KeyState, key: Key) -> KeyEvent {
    KeyEvent::new(state, key, Code::Unidentified, EventTime::from_nanos(0))
}

/// `key`'s key-down; whether the application took it.
pub(crate) fn down(t: &mut Tester, pressed: &Key) -> bool {
    let event = key(KeyState::Down(KeyPress::First), pressed.clone());
    t.platform().key(event)
}

/// `key`'s release.
pub(crate) fn up(t: &mut Tester, released: &Key) {
    let _ = t.platform().key(key(KeyState::Up, released.clone()));
}

/// `key` pressed and released; whether its key-down was taken.
pub(crate) fn press(t: &mut Tester, pressed: &Key) -> bool {
    let taken = down(t, pressed);
    up(t, pressed);
    taken
}

/// `key` pressed with `modifiers` held, and released; whether its key-down was taken.
pub(crate) fn chord(t: &mut Tester, pressed: &Key, modifiers: Modifiers) -> bool {
    let event = key(KeyState::Down(KeyPress::First), pressed.clone()).with_modifiers(modifiers);
    let taken = t.platform().key(event);
    let release = key(KeyState::Up, pressed.clone()).with_modifiers(modifiers);
    let _ = t.platform().key(release);
    taken
}

/// Tab, as a key-down and its release.
pub(crate) fn tab(t: &mut Tester) -> bool {
    press(t, &Key::Named(NamedKey::Tab))
}

/// Keys handed to the focus manager itself: from inside a callback, where the window is already
/// answering, and by the tests still on the widget harness.
pub(crate) mod to_manager {
    use flui_interaction::focus::FocusManager;
    use flui_platform::input::keyboard::{Key, KeyPress, KeyState, NamedKey};

    use super::key;

    /// `key` pressed and released; whether its key-down was taken.
    pub(crate) fn press(manager: &FocusManager, pressed: &Key) -> bool {
        let down = key(KeyState::Down(KeyPress::First), pressed.clone());
        let taken = manager.dispatch_key_event(&down).is_handled();
        let _ = manager.dispatch_key_event(&key(KeyState::Up, pressed.clone()));
        taken
    }

    /// Tab, as a key-down and its release.
    pub(crate) fn tab(manager: &FocusManager) -> bool {
        press(manager, &Key::Named(NamedKey::Tab))
    }
}
