//! What a hardware keyboard's press means on iOS and iPadOS: its key from the
//! usage `UIKey` gives, its modifiers from `UIKeyModifierFlags`, whether the
//! window or the system's keyboard is given it ([`PressRoutes`]), and its repeat
//! while it is held ([`HeldKey`]).
//!
//! Kept host-independent so unit tests run on every CI platform.

#![forbid(unsafe_code)]

use std::num::NonZeroU32;
use std::time::Duration;

use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};

use web_time::Instant;

use crate::input::apple::keys::{modifiers_of_flags, named_key, typed_text};
use crate::input::keys::is_modifier;
use crate::input::keys::repeat::{KeyRepeat, RepeatSettings};
use crate::input::physical_keys::code_of_hid_usage;

/// What the window's field makes of a hardware key: whether the system's
/// keyboard types into one now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardField {
    /// No field has the keyboard.
    None,
    /// The keyboard types into the focused field.
    Served,
    /// It does, and an input method holds marked text there.
    Composing,
}

/// Which `UIResponder` press callback delivered a hardware key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PressPhase {
    /// `pressesBegan:withEvent:`.
    Began,
    /// `pressesEnded:withEvent:`.
    Ended,
    /// `pressesCancelled:withEvent:`.
    Cancelled,
}

/// The logical [`Key`] of the key at `code`, from a `UIKey`'s character strings.
#[must_use]
pub(crate) fn extract_key(
    code: Code,
    characters: &str,
    ignoring_modifiers: &str,
    control: bool,
) -> Key {
    if let Some(named) = named_key(code) {
        return named;
    }
    let text = typed_text(characters, ignoring_modifiers, control);
    if text.is_empty() {
        // UIKit reports a hardware dead key with empty `characters` and its
        // un-modified key character in `charactersIgnoringModifiers`. Exclude
        // Control chords (e.g. Control+1), and treat alphanumeric base keys
        // (e.g. Option+E on US layout) as `Key::Dead(None)` rather than
        // reporting the base letter as a spacing accent.
        if !control {
            let mut chars = ignoring_modifiers.chars();
            if let (Some(accent), None) = (chars.next(), chars.next())
                && !accent.is_control()
            {
                return if accent.is_alphanumeric() {
                    Key::Dead(None)
                } else {
                    Key::Dead(Some(accent))
                };
            }
        }
        Key::Named(NamedKey::Unidentified)
    } else {
        Key::character(text)
    }
}

/// Translate one hardware key press reading into a [`KeyEvent`].
#[must_use]
pub(crate) fn translate_press(
    phase: PressPhase,
    usage: isize,
    characters: &str,
    ignoring_modifiers: &str,
    modifier_flags: usize,
    time: EventTime,
    pressed_as: &mut crate::input::keys::PressedAs<isize>,
) -> KeyEvent {
    let code = code_of_hid_usage(usage);
    let modifiers = modifiers_of_flags(modifier_flags);
    let key = extract_key(
        code,
        characters,
        ignoring_modifiers,
        modifiers.contains(Modifiers::CONTROL),
    );
    let state = match phase {
        PressPhase::Began => KeyState::Down(KeyPress::First),
        PressPhase::Ended | PressPhase::Cancelled => KeyState::Up,
    };
    let event = KeyEvent::new(state, key, code, time)
        .with_location(crate::input::keys::location_for_code(code))
        .with_modifiers(modifiers);
    pressed_as.settle(Some(usage), event)
}

/// The iPad's own repeat of a held key: ten a second after 400 ms, where
/// Settings > Accessibility > Keyboards starts. UIKit tells an application
/// neither the values a person chose there nor the repeats themselves.
const IPAD_REPEAT: RepeatSettings = RepeatSettings {
    rate: NonZeroU32::new(10),
    delay: Duration::from_millis(400),
};

/// Who hears one hardware key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PressRoute {
    /// The window alone, as a key event.
    Window,
    /// The system's keyboard alone: it answers with the text, the
    /// composition or the deletion the press makes, and repeats it.
    Keyboard,
    /// Both: a modifier, which the window tracks and an input method may be
    /// switched by.
    Both,
}

impl PressRoute {
    /// Whether the window hears the press.
    pub(crate) const fn reaches_window(self) -> bool {
        matches!(self, Self::Window | Self::Both)
    }

    /// Whether the press goes on to the system's keyboard.
    pub(crate) const fn reaches_keyboard(self) -> bool {
        matches!(self, Self::Keyboard | Self::Both)
    }
}

/// Which presses the system's keyboard was given, so that each release goes
/// where its press went, whatever has the focus by then.
///
/// UIKit types a hardware key into the focused text input only when the
/// responders' `pressesBegan:` passes it on (Flutter does the same with a key
/// the framework leaves, flutter/flutter@3.50.4
/// `FlutterTextInputPlugin.mm:2513-2532`). A press kept by the window reaches
/// no input method, dead key or correction, and UIKit does not repeat it.
#[derive(Debug, Default)]
pub(crate) struct PressRoutes {
    given: Vec<isize>,
}

impl PressRoutes {
    /// The presses followed at once: past it the oldest is forgotten, so
    /// releases that never came cannot grow the record.
    const MAX_GIVEN: usize = 16;

    /// Where the press or release `event` of the key at `usage` goes while
    /// the window's keyboard stands as `field`.
    pub(crate) fn route(
        &mut self,
        usage: isize,
        event: &KeyEvent,
        field: KeyboardField,
    ) -> PressRoute {
        let given = self.given.iter().position(|given| *given == usage);
        let given = given.map(|at| self.given.remove(at)).is_some();
        let modifier = is_modifier(&event.key);
        let to_keyboard = if event.state == KeyState::Up {
            given
        } else {
            goes_to_keyboard(event, modifier, field)
        };
        if to_keyboard && event.state != KeyState::Up {
            if self.given.len() == Self::MAX_GIVEN {
                self.given.remove(0);
            }
            self.given.push(usage);
        }
        match (to_keyboard, modifier) {
            (false, _) => PressRoute::Window,
            (true, false) => PressRoute::Keyboard,
            (true, true) => PressRoute::Both,
        }
    }
}

/// Whether the system's keyboard is given the press `event`.
///
/// It types text, erases with a plain Backspace, breaks the line with a plain
/// Enter and changes the input mode; a
/// composition owns every key but a Command chord, since Enter, the arrows
/// and Escape choose among its candidates. Everything else a field does with
/// a key (movement, a chord) it does by the key event, as on every
/// host.
fn goes_to_keyboard(event: &KeyEvent, modifier: bool, field: KeyboardField) -> bool {
    match field {
        KeyboardField::None => false,
        _ if modifier => true,
        _ if event.modifiers.contains(Modifiers::META) => false,
        KeyboardField::Composing => true,
        KeyboardField::Served => match &event.key {
            Key::Character(_) | Key::Dead(_) | Key::Named(NamedKey::Unidentified) => {
                !event.modifiers.contains(Modifiers::CONTROL)
            }
            // A plain Enter comes back as `insertText:"\n"`, behind the letters
            // the keyboard still holds; one with a modifier would lose it there.
            Key::Named(NamedKey::Enter) => [Modifiers::SHIFT, Modifiers::CONTROL, Modifiers::ALT]
                .iter()
                .all(|held| !event.modifiers.contains(*held)),
            Key::Named(NamedKey::Backspace) => {
                !event.modifiers.contains(Modifiers::CONTROL)
                    && !event.modifiers.contains(Modifiers::ALT)
            }
            Key::Named(
                NamedKey::Eisu
                | NamedKey::KanaMode
                | NamedKey::Katakana
                | NamedKey::Hiragana
                | NamedKey::ZenkakuHankaku
                | NamedKey::HangulMode
                | NamedKey::HanjaMode
                | NamedKey::Convert
                | NamedKey::NonConvert,
            ) => true,
            _ => false,
        },
    }
}

/// What a timer of the held key's repeat found as it fired.
#[derive(Debug, PartialEq)]
pub(crate) enum RepeatTick {
    /// The key repeats: deliver this, and arm the next.
    Repeat(KeyEvent),
    /// It fired before its time: arm it again.
    Early,
    /// Its key was released, or another repeats: nothing.
    Stale,
}

/// The repeat of the last key the window heard go down: UIKit tells its press
/// and its release and nothing between.
#[derive(Debug)]
pub(crate) struct HeldKey {
    repeat: KeyRepeat,
    /// The event each repeat delivers; `None` while no key is held.
    event: Option<KeyEvent>,
    /// The moment a timer is out for.
    armed: Option<Instant>,
}

impl Default for HeldKey {
    fn default() -> Self {
        let mut repeat = KeyRepeat::default();
        repeat.configure(IPAD_REPEAT);
        Self {
            repeat,
            event: None,
            armed: None,
        }
    }
}

impl HeldKey {
    /// The window heard `event` of the key at `usage` at `now`. A modifier
    /// neither repeats nor ends another key's repeat, but the repeats after
    /// it carry it; a key no usage names does not repeat.
    pub(crate) fn heard(&mut self, usage: isize, event: &KeyEvent, now: Instant) {
        if let Some(held) = &mut self.event {
            held.modifiers = event.modifiers;
        }
        if is_modifier(&event.key) {
            return;
        }
        let code = u32::try_from(usage).unwrap_or(0);
        if event.state == KeyState::Up {
            self.repeat.release(code);
        } else {
            self.repeat.press(code, code != 0, now);
            let mut held = event.clone();
            held.state = KeyState::Down(KeyPress::AutoRepeat);
            self.event = Some(held);
        }
        if self.repeat.due().is_none() {
            self.event = None;
        }
    }

    /// No key repeats any more: the keyboard left the window, or a press went
    /// to the system's keyboard, which repeats its own.
    pub(crate) fn stop(&mut self) {
        self.repeat.stop();
        self.event = None;
    }

    /// The moment to set a timer for, if none is out for it.
    pub(crate) fn arm(&mut self) -> Option<Instant> {
        let due = self.repeat.due().filter(|due| self.armed != Some(*due))?;
        self.armed = Some(due);
        Some(due)
    }

    /// The timer set for `at` fired at `now`, which stamps the repeat `time`.
    pub(crate) fn fired(&mut self, at: Instant, now: Instant, time: EventTime) -> RepeatTick {
        if self.armed != Some(at) {
            return RepeatTick::Stale;
        }
        self.armed = None;
        if self.repeat.due() != Some(at) {
            return RepeatTick::Stale;
        }
        let Some(event) = self.repeat.take_due(now).and(self.event.as_ref()) else {
            return RepeatTick::Early;
        };
        let mut event = event.clone();
        event.time = time;
        RepeatTick::Repeat(event)
    }
}

/// A view's hardware keyboard: where each press goes, and the repeat of the
/// one the window heard last.
#[derive(Debug, Default)]
pub(crate) struct HardwareKeys {
    routes: PressRoutes,
    pub(crate) held: HeldKey,
}

impl HardwareKeys {
    /// Where the press or release `event` of the key at `usage` goes while
    /// the window's keyboard stands as `field`. The key held before repeats
    /// no more once the system's keyboard is given another, which it repeats
    /// itself.
    pub(crate) fn press(
        &mut self,
        usage: isize,
        event: &KeyEvent,
        field: KeyboardField,
        now: Instant,
    ) -> PressRoute {
        let route = self.routes.route(usage, event, field);
        let is_down = event.state != KeyState::Up;
        if route.reaches_window() {
            self.held.heard(usage, event, now);
        } else if is_down {
            self.held.stop();
        }
        route
    }
}

/// The Enter, Tab or Backspace given to the system's keyboard, while it is
/// down. The keyboard answers one with `insertText:` or `deleteBackward`,
/// which say nothing of the key: neither its place, nor that it repeats, nor
/// that it ended a composition.
#[derive(Debug, Default)]
pub(crate) struct TypingKey {
    down: Option<Down>,
}

#[derive(Debug)]
struct Down {
    usage: isize,
    event: KeyEvent,
    /// It was pressed into a composition, which it ends.
    ends_composition: bool,
    /// The field heard it already: what the keyboard sends next is its repeat.
    is_typed: bool,
}

impl TypingKey {
    /// The keyboard is given `event` of the key at `usage` while the field
    /// stands as `field`. A key of another kind types nothing that could be
    /// taken for this one's, so this one stays.
    pub(crate) fn given(&mut self, usage: isize, event: &KeyEvent, field: KeyboardField) {
        let Key::Named(named @ (NamedKey::Enter | NamedKey::Tab | NamedKey::Backspace)) =
            &event.key
        else {
            return;
        };
        if event.state != KeyState::Up {
            self.down = Some(Down {
                usage,
                event: event.clone(),
                ends_composition: field == KeyboardField::Composing
                    && *named != NamedKey::Backspace,
                is_typed: false,
            });
        } else if self.down.as_ref().is_some_and(|down| down.usage == usage) {
            self.down = None;
        }
    }

    /// Its release may not come.
    pub(crate) fn lost(&mut self) {
        self.down = None;
    }

    /// Whether `text` is the line break or the tab of a key that ended a
    /// composition. It did its work there, so the field takes neither.
    pub(crate) fn has_ended_composition_with(&self, text: &str) -> bool {
        let named = match text {
            "\n" => NamedKey::Enter,
            "\t" => NamedKey::Tab,
            _ => return false,
        };
        (self.down.as_ref())
            .is_some_and(|down| down.ends_composition && down.event.key == Key::Named(named))
    }

    /// The press and the release the window hears as the keyboard answers
    /// `named` at `time`: of the hardware key that is down, a repeat after
    /// its first, or of the key at `code` on the screen's keyboard.
    pub(crate) fn typed(&mut self, named: NamedKey, code: Code, time: EventTime) -> [KeyEvent; 2] {
        let key = Key::Named(named);
        let down = self.down.as_mut().filter(|down| down.event.key == key);
        let mut press = match down {
            Some(down) => {
                let mut event = down.event.clone();
                if std::mem::replace(&mut down.is_typed, true) {
                    event.state = KeyState::Down(KeyPress::AutoRepeat);
                }
                event
            }
            None => KeyEvent::new(KeyState::Down(KeyPress::First), key, code, time),
        };
        press.time = time;
        let mut release = press.clone();
        release.state = KeyState::Up;
        [press, release]
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::input::keyboard::Location;

    use super::*;

    /// `UIKeyModifierControl` and `UIKeyModifierCommand` (`UICommand.h`).
    const CONTROL: usize = 1 << 18;
    const COMMAND: usize = 1 << 20;

    /// USB HID usages of the keyboard page.
    mod usage {
        pub(super) const C: isize = 0x06;
        pub(super) const UP_ARROW: isize = 0x52;
        pub(super) const LANG1: isize = 0x90;
        pub(super) const RIGHT_COMMAND: isize = 0xE7;
    }

    #[test]
    fn translate_press_handles_ctrl_chords_cancelled_releases_and_modifiers() {
        let mut pressed_as = crate::input::keys::PressedAs::default();
        let t = EventTime::from_nanos(1_000);

        // Ctrl+C yields "c" instead of C0 "\u{3}".
        let down = translate_press(
            PressPhase::Began,
            usage::C,
            "\u{3}",
            "c",
            CONTROL,
            t,
            &mut pressed_as,
        );
        assert_eq!(down.state, KeyState::Down(KeyPress::First));
        assert_eq!(down.code, Code::KeyC);
        assert_eq!(down.key, Key::character("c"));
        assert_eq!(down.modifiers, Modifiers::CONTROL);

        // Cancelled press maps to KeyState::Up so keys never stick.
        let cancelled = translate_press(
            PressPhase::Cancelled,
            usage::C,
            "\u{3}",
            "c",
            CONTROL,
            t,
            &mut pressed_as,
        );
        assert_eq!(cancelled.state, KeyState::Up);
        assert_eq!(cancelled.key, Key::character("c"));

        // Right Command reports Location::Right and NamedKey::Meta.
        let cmd = translate_press(
            PressPhase::Began,
            usage::RIGHT_COMMAND,
            "",
            "",
            COMMAND,
            t,
            &mut pressed_as,
        );
        assert_eq!(cmd.code, Code::MetaRight);
        assert_eq!(cmd.key, Key::Named(NamedKey::Meta));
        assert_eq!(cmd.location, Location::Right);

        let cmd_up = translate_press(
            PressPhase::Ended,
            usage::RIGHT_COMMAND,
            "",
            "",
            0,
            t,
            &mut pressed_as,
        );
        assert_eq!(cmd_up.state, KeyState::Up);
        assert_eq!(cmd_up.code, Code::MetaRight);
        assert_eq!(cmd_up.modifiers, Modifiers::NONE);
    }

    /// A key that types no text is named by its usage, whatever sentinel UIKit
    /// puts in its characters.
    #[test]
    fn a_press_that_types_no_text_is_named_by_its_usage() {
        for (usage, characters, code, named) in [
            (
                usage::UP_ARROW,
                "UIKeyInputUpArrow",
                Code::ArrowUp,
                NamedKey::ArrowUp,
            ),
            (usage::LANG1, "", Code::Lang1, NamedKey::KanaMode),
        ] {
            let press = translate_press(
                PressPhase::Began,
                usage,
                characters,
                characters,
                0,
                EventTime::from_nanos(1),
                &mut crate::input::keys::PressedAs::default(),
            );
            assert_eq!(press.code, code);
            assert_eq!(press.key, Key::Named(named), "{code:?}");
        }
    }

    const DOWN: KeyState = KeyState::Down(KeyPress::First);

    fn event(state: KeyState, key: Key, modifiers: Modifiers) -> KeyEvent {
        KeyEvent::new(state, key, Code::Unidentified, EventTime::from_nanos(1))
            .with_modifiers(modifiers)
    }

    /// The system's keyboard is given what types, erases or changes the input
    /// mode in a focused field, and everything but a Command chord while it
    /// composes; the window alone hears the rest, and all of it without a
    /// field.
    #[test]
    fn the_keyboard_is_given_what_a_field_is_typed_with() {
        use KeyboardField::{Composing, None, Served};
        use PressRoute::{Both, Keyboard, Window};
        let named = Key::Named;
        let (plain, shift) = (Modifiers::NONE, Modifiers::SHIFT);
        let (control, option, command) = (Modifiers::CONTROL, Modifiers::ALT, Modifiers::META);
        for (key, modifiers, served, composing) in [
            (Key::character("a"), plain, Keyboard, Keyboard),
            (Key::character("A"), shift, Keyboard, Keyboard),
            (Key::character("´"), option, Keyboard, Keyboard),
            (Key::character(" "), plain, Keyboard, Keyboard),
            (named(NamedKey::Unidentified), option, Keyboard, Keyboard),
            (Key::Dead(Some('`')), plain, Keyboard, Keyboard),
            (Key::character("a"), control, Window, Keyboard),
            (Key::character("c"), command, Window, Window),
            (named(NamedKey::Backspace), plain, Keyboard, Keyboard),
            (named(NamedKey::Backspace), option, Window, Keyboard),
            (named(NamedKey::Backspace), command, Window, Window),
            (named(NamedKey::Backspace), control, Window, Keyboard),
            (named(NamedKey::Eisu), plain, Keyboard, Keyboard),
            (named(NamedKey::KanaMode), plain, Keyboard, Keyboard),
            (named(NamedKey::Katakana), plain, Keyboard, Keyboard),
            (named(NamedKey::Hiragana), plain, Keyboard, Keyboard),
            (named(NamedKey::ZenkakuHankaku), plain, Keyboard, Keyboard),
            (named(NamedKey::HangulMode), plain, Keyboard, Keyboard),
            (named(NamedKey::HanjaMode), plain, Keyboard, Keyboard),
            (named(NamedKey::Convert), plain, Keyboard, Keyboard),
            (named(NamedKey::NonConvert), plain, Keyboard, Keyboard),
            (named(NamedKey::Enter), plain, Keyboard, Keyboard),
            (named(NamedKey::Enter), shift, Window, Keyboard),
            (named(NamedKey::Tab), plain, Window, Keyboard),
            (named(NamedKey::ArrowDown), plain, Window, Keyboard),
            (named(NamedKey::Escape), plain, Window, Keyboard),
            (named(NamedKey::Shift), shift, Both, Both),
            (named(NamedKey::Meta), command, Both, Both),
        ] {
            for (field, route) in [(None, Window), (Served, served), (Composing, composing)] {
                assert_eq!(
                    PressRoutes::default().route(4, &event(DOWN, key.clone(), modifiers), field),
                    route,
                    "{key:?} with {modifiers:?}, {field:?}"
                );
            }
        }
    }

    /// A release goes where its press went, though the field came, went or
    /// ended its composition in between, and only once.
    #[test]
    fn a_release_follows_its_press() {
        let mut routes = PressRoutes::default();
        let a = |state| event(state, Key::character("a"), Modifiers::NONE);
        let shift = |state| event(state, Key::Named(NamedKey::Shift), Modifiers::NONE);

        assert_eq!(
            routes.route(4, &a(DOWN), KeyboardField::Served),
            PressRoute::Keyboard
        );
        assert_eq!(
            routes.route(4, &a(KeyState::Up), KeyboardField::None),
            PressRoute::Keyboard
        );
        assert_eq!(
            routes.route(4, &a(KeyState::Up), KeyboardField::Served),
            PressRoute::Window
        );

        assert_eq!(
            routes.route(4, &a(DOWN), KeyboardField::None),
            PressRoute::Window
        );
        assert_eq!(
            routes.route(4, &a(KeyState::Up), KeyboardField::Served),
            PressRoute::Window
        );

        assert_eq!(
            routes.route(225, &shift(DOWN), KeyboardField::Served),
            PressRoute::Both
        );
        assert!(PressRoute::Both.reaches_keyboard() && PressRoute::Both.reaches_window());
        assert_eq!(
            routes.route(225, &shift(KeyState::Up), KeyboardField::None),
            PressRoute::Both
        );
    }

    /// Releases that never come cannot grow the record, and the last press
    /// is the one it keeps.
    #[test]
    fn presses_never_released_are_forgotten() {
        let mut routes = PressRoutes::default();
        for usage in 0..100 {
            let press = event(DOWN, Key::character("a"), Modifiers::NONE);
            routes.route(usage, &press, KeyboardField::Served);
        }
        assert_eq!(routes.given.len(), PressRoutes::MAX_GIVEN);
        let release = event(KeyState::Up, Key::character("a"), Modifiers::NONE);
        assert_eq!(
            routes.route(99, &release, KeyboardField::Served),
            PressRoute::Keyboard
        );
    }

    /// A held key repeats after 400 ms and every 100 ms, with the modifiers
    /// held by then, until its release; a timer left from before repeats
    /// nothing.
    #[test]
    fn a_held_key_repeats_until_it_is_released() {
        let start = Instant::now();
        let ms = |ms| start + Duration::from_millis(ms);
        let time = EventTime::from_nanos;
        let mut held = HeldKey::default();
        let right = |state| event(state, Key::Named(NamedKey::ArrowRight), Modifiers::NONE);

        held.heard(79, &right(DOWN), start);
        assert_eq!(held.arm(), Some(ms(400)));
        assert_eq!(held.arm(), None, "one timer for one moment");
        assert_eq!(held.fired(ms(400), ms(399), time(2)), RepeatTick::Early);
        assert_eq!(held.arm(), Some(ms(400)), "armed again");

        let shift = event(DOWN, Key::Named(NamedKey::Shift), Modifiers::SHIFT);
        held.heard(225, &shift, ms(100));
        let RepeatTick::Repeat(repeat) = held.fired(ms(400), ms(400), time(3)) else {
            panic!("the key is still held");
        };
        assert_eq!(repeat.state, KeyState::Down(KeyPress::AutoRepeat));
        assert_eq!(repeat.key, Key::Named(NamedKey::ArrowRight));
        assert_eq!(repeat.modifiers, Modifiers::SHIFT);
        assert_eq!(repeat.time, time(3));
        assert_eq!(held.arm(), Some(ms(500)));

        held.heard(79, &right(KeyState::Up), ms(450));
        assert_eq!(held.arm(), None);
        assert_eq!(held.fired(ms(500), ms(500), time(4)), RepeatTick::Stale);

        held.heard(79, &right(DOWN), ms(600));
        assert_eq!(held.arm(), Some(ms(1000)));
        held.stop();
        assert_eq!(held.fired(ms(1000), ms(1000), time(5)), RepeatTick::Stale);

        held.heard(0, &right(DOWN), ms(1100));
        assert_eq!(held.arm(), None, "no usage names the key");
    }

    /// A second press of a key whose release never came goes where it goes
    /// now, and so does its release.
    #[test]
    fn a_press_replaces_one_whose_release_was_lost() {
        let mut routes = PressRoutes::default();
        let a = |state| event(state, Key::character("a"), Modifiers::NONE);
        routes.route(4, &a(DOWN), KeyboardField::Served);
        for state in [DOWN, KeyState::Up] {
            assert_eq!(
                routes.route(4, &a(state), KeyboardField::None),
                PressRoute::Window,
                "{state:?}"
            );
        }
    }

    /// A key the system's keyboard is given ends the repeat of the one held
    /// before; a modifier both hear does not.
    #[test]
    fn a_key_given_to_the_keyboard_ends_the_windows_repeat() {
        let now = Instant::now();
        let mut keys = HardwareKeys::default();
        let press = |key, modifiers| event(DOWN, key, modifiers);
        let right = press(Key::Named(NamedKey::ArrowRight), Modifiers::NONE);
        keys.press(79, &right, KeyboardField::Served, now);
        assert!(keys.held.arm().is_some());
        let shift = press(Key::Named(NamedKey::Shift), Modifiers::SHIFT);
        keys.press(225, &shift, KeyboardField::Served, now);
        assert!(keys.held.event.is_some(), "a modifier");
        let a = press(Key::character("A"), Modifiers::SHIFT);
        keys.press(4, &a, KeyboardField::Served, now);
        assert!(keys.held.event.is_none(), "a letter");
    }

    /// Enter and Tab pressed into a composition end it while they are down,
    /// whatever else goes down meanwhile; a key pressed into none does not.
    #[test]
    fn enter_and_tab_end_a_composition() {
        for (named, usage, text, other) in [
            (NamedKey::Enter, 40, "\n", "\t"),
            (NamedKey::Tab, 43, "\t", "\n"),
        ] {
            for (field, ends) in [
                (KeyboardField::Composing, true),
                (KeyboardField::Served, false),
            ] {
                let mut typing = TypingKey::default();
                let key = |state| event(state, Key::Named(named), Modifiers::NONE);
                typing.given(usage, &key(DOWN), field);
                assert_eq!(typing.has_ended_composition_with(text), ends, "{field:?}");
                assert!(!typing.has_ended_composition_with(other), "{field:?}");
                let shift = event(DOWN, Key::Named(NamedKey::Shift), Modifiers::SHIFT);
                typing.given(225, &shift, KeyboardField::Served);
                assert_eq!(typing.has_ended_composition_with(text), ends, "with Shift");
                typing.given(usage, &key(KeyState::Up), field);
                assert!(!typing.has_ended_composition_with(text), "released");
            }
        }
        let mut typing = TypingKey::default();
        let backspace = event(DOWN, Key::Named(NamedKey::Backspace), Modifiers::NONE);
        typing.given(42, &backspace, KeyboardField::Composing);
        assert!(!typing.has_ended_composition_with("\n"), "it erases there");
        typing.given(
            40,
            &event(DOWN, Key::Named(NamedKey::Enter), Modifiers::NONE),
            KeyboardField::Composing,
        );
        typing.lost();
        assert!(!typing.has_ended_composition_with("\n"), "a lost release");
    }

    /// What the keyboard answers of a held hardware key is a press and then
    /// repeats of that key, where it stands; with none held it is a press of
    /// the key on the screen each time.
    #[test]
    fn the_keyboard_answers_a_held_key_with_its_repeats() {
        let mut typing = TypingKey::default();
        let numpad = KeyEvent::new(
            DOWN,
            Key::Named(NamedKey::Enter),
            Code::NumpadEnter,
            EventTime::from_nanos(1),
        )
        .with_location(Location::Numpad);
        typing.given(88, &numpad, KeyboardField::Served);
        let mut answer = |named, at| {
            let time = EventTime::from_nanos(at);
            let [press, release] = typing.typed(named, Code::Enter, time);
            assert_eq!(release.state, KeyState::Up);
            assert_eq!(release.code, press.code);
            assert_eq!((press.time, release.time), (time, time));
            (press.state, press.code, press.location)
        };
        let repeat = KeyState::Down(KeyPress::AutoRepeat);
        let first = answer(NamedKey::Enter, 2);
        assert_eq!(first, (DOWN, Code::NumpadEnter, Location::Numpad));
        let second = answer(NamedKey::Enter, 3);
        assert_eq!(second, (repeat, Code::NumpadEnter, Location::Numpad));
        let other = answer(NamedKey::Backspace, 4);
        assert_eq!(other, (DOWN, Code::Enter, Location::Standard));

        let mut release = numpad;
        release.state = KeyState::Up;
        typing.given(88, &release, KeyboardField::Served);
        for _ in 0..2 {
            let [press, _] = typing.typed(NamedKey::Enter, Code::Enter, EventTime::from_nanos(5));
            assert_eq!((press.state, press.code), (DOWN, Code::Enter));
        }
    }

    #[test]
    fn dead_key_extracts_accent_when_characters_is_empty() {
        assert_eq!(
            extract_key(Code::Backquote, "", "`", false),
            Key::Dead(Some('`'))
        );
        assert_eq!(
            extract_key(Code::Quote, "", "\u{00b4}", false),
            Key::Dead(Some('\u{00b4}'))
        );
        assert_eq!(
            extract_key(Code::KeyE, "", "e", false),
            Key::Dead(None),
            "Option+letter dead key must not report base letter as spacing accent"
        );
        assert_eq!(
            extract_key(Code::Digit1, "", "1", true),
            Key::Named(NamedKey::Unidentified),
            "Control chord with empty characters is not a dead key"
        );
        assert_eq!(
            extract_key(Code::Unidentified, "", "", false),
            Key::Named(NamedKey::Unidentified)
        );
    }
}
