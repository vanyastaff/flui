//! Which focus owned each held key, and the presentation's input modality.
//!
//! A key's repeats and its release belong to whoever received its key-down.
//! Enter that opens a page must not have its auto-repeats type into the field
//! the new page focuses, and a release whose press went to another window must
//! not activate anything here. The ledger records, per held key, the traversal
//! unit that started the key walk at key-down (primary focus, or an unfocused
//! key claimant); a repeat or release reaches the focus walk only while that
//! unit still starts it. A release that arrives after focus moved to another
//! unit is no key event anywhere: the path that heard the press is told its
//! key was cancelled instead, so what the press began (a keyboard scroll) ends
//! without anything activating.

use std::rc::{Rc, Weak};

use flui_platform::input::keyboard::{
    Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, NamedKey,
};

use super::FocusNode;
use crate::ids::FocusNodeId;

/// Whether focus should be shown: the last input that moved or used focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputModality {
    /// A pointer press came last; focus moved by it is not indicated.
    Pointer,
    /// A key, traversal or assistive technology came last.
    Keyboard,
}

/// One held key. A physical key is its [`Code`]; a key the platform could not
/// place physically is named by its meaning instead. The pointer's back
/// button, delivered as a `BrowserBack` key, is held apart from any keyboard
/// key, so it neither ends nor is ended by a keyboard's own Back key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum KeyId {
    Physical(Code),
    Logical(Key),
    PointerBack,
}

impl KeyId {
    /// The keyboard key `event` names.
    pub(super) fn of(event: &KeyEvent) -> Self {
        if event.code == Code::Unidentified {
            Self::Logical(event.key.clone())
        } else {
            Self::Physical(event.code)
        }
    }
}

/// Who received a held key's key-down.
#[derive(Debug, Clone)]
enum KeyOrigin {
    /// An input method took it; none of the key's events reach the walk.
    Ime,
    /// The focus walk took it.
    Focus {
        /// The traversal unit that started the key walk at key-down, if any.
        unit: Option<FocusNodeId>,
        /// The press, as its path is told of it when the key is cancelled.
        press: HeldPress,
    },
}

/// A key-down the focus walk took, and where that walk started.
#[derive(Debug, Clone)]
pub(super) struct HeldPress {
    /// The node whose path heard the press.
    pub(super) leaf: Option<Weak<FocusNode>>,
    /// The key-down itself.
    pub(super) event: KeyEvent,
}

/// What the ledger lets through to the focus walk.
#[derive(Debug)]
pub(super) enum Admission {
    /// A first key-down: deliver to the focus walk.
    Press,
    /// A repeat or release of a key whose key-down this unit received.
    Continuation,
    /// The release of a key whose key-down another unit's walk took, after
    /// focus moved: the release reaches no key handler, and the press's path
    /// is told the key was cancelled.
    Cancelled(HeldPress),
    /// The release of a key without a code that matches no key-down held for
    /// it: global handlers saw it, the walk does not, and the focus manager
    /// logs it once the ledger is let go, since a log subscriber may call back
    /// into the manager.
    Orphan,
    /// An input method's key, the release of a key with a code no key-down
    /// was held for, or a repeat of a key whose key-down went to another unit:
    /// global handlers saw it, the walk does not.
    Withheld,
}

#[derive(Debug, Default)]
struct PressedKeys(smallvec::SmallVec<[(KeyId, KeyOrigin); 4]>);

impl PressedKeys {
    fn get(&self, id: &KeyId) -> Option<&KeyOrigin> {
        self.0
            .iter()
            .find_map(|(held, origin)| (held == id).then_some(origin))
    }

    fn get_mut(&mut self, id: &KeyId) -> Option<&mut KeyOrigin> {
        self.0
            .iter_mut()
            .find_map(|(held, origin)| (held == id).then_some(origin))
    }

    fn insert(&mut self, id: KeyId, origin: KeyOrigin) {
        if let Some(existing) = self.get_mut(&id) {
            *existing = origin;
        } else {
            self.0.push((id, origin));
        }
    }

    fn remove(&mut self, id: &KeyId) -> Option<KeyOrigin> {
        let at = self.0.iter().position(|(held, _)| held == id)?;
        Some(self.0.swap_remove(at).1)
    }

    fn keys(&self) -> impl Iterator<Item = &KeyId> {
        self.0.iter().map(|(held, _)| held)
    }

    fn drain(&mut self) -> impl Iterator<Item = (KeyId, KeyOrigin)> + '_ {
        self.0.drain(..)
    }
}

#[derive(Debug, Default)]
pub(super) struct KeyLedger {
    pressed: PressedKeys,
}

impl KeyLedger {
    /// Remove and return any unreleased press for `id` belonging to another unit
    /// (or no unit) that a new `Down(First | Unpaired)` supersedes, before the
    /// new press updates modality or is admitted.
    pub(super) fn take_superseded(
        &mut self,
        id: &KeyId,
        event: &KeyEvent,
        unit: Option<FocusNodeId>,
    ) -> Option<HeldPress> {
        if !matches!(
            event.state,
            KeyState::Down(KeyPress::First | KeyPress::Unpaired)
        ) {
            return None;
        }
        if let Some(KeyOrigin::Focus { unit: pressed, .. }) = self.pressed.get(id)
            && (*pressed != unit || pressed.is_none())
            && let Some(KeyOrigin::Focus { press, .. }) = self.pressed.remove(id)
            && press.leaf.is_some()
        {
            return Some(press);
        }
        None
    }

    /// Clear any held press for `id` whose `KeyState::Up` was consumed by a
    /// global key handler before reaching the focus walk.
    pub(super) fn release_consumed(&mut self, id: &KeyId) {
        self.pressed.remove(id);
    }

    /// Record a key-down of the key `id`, or check a repeat or release
    /// against its key-down. `unit` is the traversal unit starting the key
    /// walk now (primary focus or unfocused-key claimant), and `leaf` is the
    /// node that walk starts at. Callers invoke [`Self::take_superseded`] first
    /// so any earlier press for another unit is cancelled before admission.
    /// A release clears the key's record whatever it admits.
    pub(super) fn admit(
        &mut self,
        id: KeyId,
        event: &KeyEvent,
        unit: Option<FocusNodeId>,
        leaf: Option<&Rc<FocusNode>>,
    ) -> Admission {
        match event.state {
            KeyState::Down(press @ (KeyPress::First | KeyPress::Unpaired)) => {
                let ime = is_ime_event(event);
                // A key-down no release follows is held by nobody: recorded,
                // it would stay held until the next blur cancelled it.
                if press == KeyPress::Unpaired {
                    return if ime {
                        Admission::Withheld
                    } else {
                        Admission::Press
                    };
                }
                let origin = if ime {
                    KeyOrigin::Ime
                } else {
                    KeyOrigin::Focus {
                        unit,
                        press: HeldPress {
                            leaf: leaf.map(Rc::downgrade),
                            event: event.clone(),
                        },
                    }
                };
                self.pressed.insert(id, origin);
                if ime {
                    Admission::Withheld
                } else {
                    Admission::Press
                }
            }
            KeyState::Down(KeyPress::AutoRepeat) => match self.pressed.get(&id) {
                Some(KeyOrigin::Focus { unit: pressed, .. })
                    if pressed.is_some() && *pressed == unit =>
                {
                    Admission::Continuation
                }
                _ => Admission::Withheld,
            },
            KeyState::Up => match self.pressed.remove(&id) {
                Some(KeyOrigin::Focus { unit: pressed, .. })
                    if pressed.is_some() && pressed == unit =>
                {
                    Admission::Continuation
                }
                Some(KeyOrigin::Focus { press, .. }) => {
                    if press.leaf.is_some() {
                        Admission::Cancelled(press)
                    } else {
                        Admission::Withheld
                    }
                }
                // `KeyEvent`'s contract: a code-less key's release carries the
                // key its key-down did, so one that matches nothing is an orphan
                // the focus manager reports.
                None if matches!(id, KeyId::Logical(_)) => Admission::Orphan,
                Some(KeyOrigin::Ime) | None => Admission::Withheld,
            },
        }
    }

    /// The key-down or repeat `event` moved focus by traversal: the key's
    /// further repeats belong to the unit that now has it (a held Tab keeps
    /// moving), walking from `leaf`. A release has cleared its record already.
    pub(super) fn rebind(
        &mut self,
        id: &KeyId,
        event: &KeyEvent,
        unit: Option<FocusNodeId>,
        leaf: Option<&Rc<FocusNode>>,
    ) {
        if matches!(event.state, KeyState::Down(_))
            && let Some(KeyOrigin::Focus {
                unit: pressed,
                press,
            }) = self.pressed.get_mut(id)
        {
            *pressed = unit;
            press.leaf = leaf.map(Rc::downgrade);
        }
    }

    /// Whether a key other than `id` is held.
    pub(super) fn holds_another(&self, id: &KeyId) -> bool {
        self.pressed.keys().any(|held| held != id)
    }

    /// Forget every held key: the window lost activation, or its focus owner
    /// closed, and the releases will not arrive here. Returns the presses the
    /// focus walk took, whose paths are owed a cancellation.
    pub(super) fn forget(&mut self) -> Vec<HeldPress> {
        self.pressed
            .drain()
            .filter_map(|(_, origin)| match origin {
                KeyOrigin::Focus { press, .. } => Some(press),
                KeyOrigin::Ime => None,
            })
            .collect()
    }
}

/// Whether `event` belongs to an active IME composition or `NamedKey::Process`.
pub(super) fn is_ime_event(event: &KeyEvent) -> bool {
    event.composition == ImeComposition::Active || event.key == Key::Named(NamedKey::Process)
}

/// Whether `key` only modifies other keys. Pressing one does not show focus:
/// Alt on its way to Alt+Tab, or Shift before a click, says nothing about how
/// the user is moving focus.
pub(crate) fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::CapsLock
                | NamedKey::Control
                | NamedKey::Fn
                | NamedKey::FnLock
                | NamedKey::Meta
                | NamedKey::NumLock
                | NamedKey::ScrollLock
                | NamedKey::Shift
                | NamedKey::Symbol
                | NamedKey::SymbolLock
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_platform::EventTime;

    fn key_event(state: KeyState, code: Code) -> KeyEvent {
        KeyEvent::new(
            state,
            Key::Named(NamedKey::Enter),
            code,
            EventTime::from_nanos(0),
        )
    }

    #[test]
    fn none_unit_press_never_matches_continuations_or_emits_phantom_cancel() {
        let mut ledger = KeyLedger::default();
        let id = KeyId::Physical(Code::Enter);
        let down = key_event(KeyState::Down(KeyPress::First), Code::Enter);
        let repeat = key_event(KeyState::Down(KeyPress::AutoRepeat), Code::Enter);
        let up = key_event(KeyState::Up, Code::Enter);

        assert!(matches!(
            ledger.admit(id.clone(), &down, None, None),
            Admission::Press
        ));
        assert!(matches!(
            ledger.admit(id.clone(), &repeat, None, None),
            Admission::Withheld
        ));
        assert!(matches!(
            ledger.admit(id.clone(), &up, None, None),
            Admission::Withheld
        ));
        assert!(ledger.forget().is_empty());

        // A `None`-unit press with no leaf is evicted silently by `take_superseded`.
        assert!(matches!(
            ledger.admit(id.clone(), &down, None, None),
            Admission::Press
        ));
        assert!(ledger.take_superseded(&id, &down, None).is_none());
        assert!(ledger.forget().is_empty());

        // A `None`-unit press that carries a leaf is returned by `take_superseded`
        // even when the new press also has `unit == None`.
        let node = FocusNode::with_debug_label("leaf");
        assert!(matches!(
            ledger.admit(id.clone(), &down, None, Some(&node)),
            Admission::Press
        ));
        assert!(ledger.take_superseded(&id, &down, None).is_some());
        assert!(ledger.forget().is_empty());
    }
}
