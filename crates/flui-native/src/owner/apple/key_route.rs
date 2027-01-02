//! Who hears a key of an AppKit window, in what order (ADR-0535 §3 to §5).
//!
//! AppKit asks the window's view about a key equivalent, then the menu bar, then
//! sends the key as `keyDown:`. The view runs the whole chain inside the first
//! question, so that each key is acted on once: the input method and the handler
//! (together the content), then the menu bar. [`KeyRoute`] keeps what that takes and
//! names no AppKit type, so every order of answers is tested without a Mac.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::input::keyboard::{Key, KeyEvent, KeyState, Modifiers};

/// A key with its modifiers: what a menu entry's key and the handler's are compared by.
#[derive(Clone, Debug)]
pub(crate) struct Chord {
    pub(crate) key: Key,
    pub(crate) modifiers: Modifiers,
}

impl Chord {
    /// The chord of `event`: a lock that is on is no part of it.
    pub(crate) fn of(event: &KeyEvent) -> Self {
        Self {
            key: event.key.clone(),
            modifiers: event.modifiers.without_locks(),
        }
    }

    /// Command with the letter `letter`, and Shift where `shift`.
    pub(crate) fn command(letter: &str, shift: bool) -> Self {
        Self {
            key: Key::character(letter),
            modifiers: if shift {
                Modifiers::META | Modifiers::SHIFT
            } else {
                Modifiers::META
            },
        }
    }
}

/// A letter is one key whatever its case: Shift and Caps Lock change the text a
/// layout gives, not which key a menu entry names.
impl PartialEq for Chord {
    fn eq(&self, other: &Self) -> bool {
        let same_key = match (&self.key, &other.key) {
            (Key::Character(one), Key::Character(two)) => {
                one.as_str().eq_ignore_ascii_case(two.as_str())
            }
            (one, two) => one == two,
        };
        same_key && self.modifiers == other.modifiers
    }
}

/// What the content did with a key so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyDisposition {
    /// Nothing: an input method that passes a key over says nothing about it.
    Nothing,
    /// The input method used it: it changed the text.
    ByInputMethod,
    /// The handler has it: it took the key, or was not asked yet.
    ByHandler,
    /// The handler left it.
    Left,
}

/// One key on its way through the content.
#[derive(Debug)]
pub(crate) struct Press<E> {
    /// The event, as AppKit sent it.
    pub(crate) event: E,
    /// Whether a composition was open as the key arrived.
    pub(crate) composing: bool,
    /// Whether the menu bar is owed the key once the content left it: AppKit asked
    /// about a key equivalent.
    owed_to_bar: bool,
    key_disposition: Cell<KeyDisposition>,
    /// Whether the question about it was answered already.
    answered: Cell<bool>,
    /// The key as the handler was given it.
    given: RefCell<Option<Chord>>,
}

impl<E> Press<E> {
    /// The input method changed the text for this key.
    pub(crate) fn used(&self) {
        if self.key_disposition.get() == KeyDisposition::Nothing {
            self.key_disposition.set(KeyDisposition::ByInputMethod);
        }
    }

    /// The handler is given `event`; whether that is this key, with the menu bar to
    /// come after it. Another key's release or a modifier that arrives while the
    /// handler has this one (it may run a loop of its own) says nothing about it.
    pub(crate) fn given(&self, event: &KeyEvent) -> bool {
        if self.was_given() || !matches!(event.state, KeyState::Down(_)) {
            return false;
        }
        self.key_disposition.set(KeyDisposition::ByHandler);
        let before = self.given.replace(Some(Chord::of(event)));
        drop(before);
        self.owed_to_bar
    }

    /// Whether the handler was given the key already: an input method may bind several
    /// commands to one key, which is one key for the handler still.
    pub(crate) fn was_given(&self) -> bool {
        matches!(
            self.key_disposition.get(),
            KeyDisposition::ByHandler | KeyDisposition::Left
        )
    }

    /// The handler left the key. `true` where the question about it was answered
    /// before, so that the caller offers it to the menu bar ([`KeyRoute::offer_late`]).
    pub(crate) fn left(&self) -> bool {
        self.key_disposition.set(KeyDisposition::Left);
        self.answered.get()
    }

    /// Whether the content is done with the key, or will answer for it later.
    fn is_the_contents(&self) -> bool {
        match self.key_disposition.get() {
            KeyDisposition::Nothing => self.composing,
            KeyDisposition::ByInputMethod | KeyDisposition::ByHandler => true,
            KeyDisposition::Left => false,
        }
    }
}

/// The last question about a key equivalent, and whether it was answered with no.
#[derive(Debug)]
struct KeyQuestion<E> {
    event: E,
    declined: bool,
}

/// What AppKit asks about: one key equivalent.
#[derive(Clone, Debug)]
pub(crate) struct KeyEquivalent<E> {
    pub(crate) event: E,
    pub(crate) kind: KeyKind,
    /// Whether the key is held and repeats.
    pub(crate) repeats: bool,
    /// Whether a composition is open.
    pub(crate) composing: bool,
}

/// How a key equivalent reached the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyKind {
    /// A key like any other.
    Plain,
    /// Held with Fn: the menu bar comes before an input method, which would type its
    /// letter.
    HeldWithFn,
}

impl KeyKind {
    /// The kind of a key that types `text` without its modifiers, whose event has the
    /// Function flag where `function`. The arrows, the function keys and their like
    /// carry the flag with no Fn held; AppKit names them by private characters.
    pub(crate) fn of(function: bool, text: &str) -> Self {
        let is_function_key =
            (text.chars().next()).is_some_and(|c| ('\u{F700}'..='\u{F8FF}').contains(&c));
        if function && !is_function_key {
            Self::HeldWithFn
        } else {
            Self::Plain
        }
    }
}

/// One view's keys. `E` is the event, equal to itself alone.
#[derive(Debug)]
pub(crate) struct KeyRoute<E> {
    key_question: RefCell<Option<KeyQuestion<E>>>,
    /// Whether the content took the last key equivalent that was pressed: its repeats
    /// are the content's too, as a binding may leave them on purpose.
    took_press: Cell<bool>,
    /// The key the content is hearing on this stack.
    press: RefCell<Option<Rc<Press<E>>>>,
    /// The key the menu bar is offered now.
    offered_key: RefCell<Option<OfferedKey>>,
}

/// A key the menu bar is offered, by what the handler had of it.
#[derive(Debug)]
enum OfferedKey {
    /// Nothing yet: it is given the key where the bar leaves it.
    Early,
    /// The key, which it left.
    Left(Chord),
    /// Nothing: the input method passed the key over in silence.
    Unheard,
}

impl OfferedKey {
    fn after(given: Option<Chord>) -> Self {
        given.map_or(Self::Unheard, Self::Left)
    }
}

impl<E> Default for KeyRoute<E> {
    fn default() -> Self {
        Self {
            key_question: RefCell::new(None),
            took_press: Cell::new(false),
            press: RefCell::new(None),
            offered_key: RefCell::new(None),
        }
    }
}

impl<E: Clone + PartialEq> KeyRoute<E> {
    /// AppKit asks whether the view acts for `key_question`, while `current` is the event the
    /// application is handling: the answer.
    ///
    /// `content` gives the key to the input method or the handler, and `bar` offers it
    /// to the menu bar.
    pub(crate) fn key_equivalent(
        &self,
        KeyEquivalent {
            event,
            kind,
            repeats,
            composing,
        }: KeyEquivalent<E>,
        current: Option<&E>,
        content: impl FnOnce(),
        bar: impl FnOnce(&E) -> bool,
    ) -> bool {
        if let Some(key_question) = &*self.key_question.borrow() {
            if key_question.event == event {
                return !key_question.declined;
            }
            // The second key AppKit makes of a press the view left: Escape after
            // Command-period, Command-plus after Command-equals.
            if key_question.declined && current == Some(&key_question.event) {
                return false;
            }
        }
        self.record(event.clone(), false);
        let is_the_contents = repeats && self.took_press.get();
        let mut bar = (!is_the_contents).then_some(bar);
        if kind == KeyKind::HeldWithFn
            && let Some(bar) = bar.take()
            && self.offer(OfferedKey::Early, || bar(&event))
        {
            self.took_press.set(false);
            return true;
        }
        let press = self.press_content(event.clone(), composing, !is_the_contents, content);
        press.answered.set(true);
        let took = is_the_contents || press.is_the_contents();
        self.took_press.set(took);
        let taken = took
            || bar.is_some_and(|bar| {
                let given = press.given.borrow().clone();
                self.offer(OfferedKey::after(given), || bar(&event))
            });
        if !taken {
            self.record(event, true);
        }
        taken
    }

    /// `keyDown:` brings `event`: the content hears it, unless it heard it as a key
    /// equivalent already.
    pub(crate) fn key_down(&self, event: E, composing: bool, content: impl FnOnce()) {
        let heard = self
            .key_question
            .borrow()
            .as_ref()
            .is_some_and(|key_question| key_question.event == event);
        if !heard {
            let _press = self.press_content(event, composing, false, content);
        }
    }

    /// Offer the menu bar a key the handler left after the view answered for it.
    pub(crate) fn offer_late(&self, press: &Press<E>, bar: impl FnOnce(&E) -> bool) {
        let given = press.given.borrow().clone();
        self.offer(OfferedKey::after(given), || bar(&press.event));
    }

    /// The key the content is hearing on this stack.
    pub(crate) fn press(&self) -> Option<Rc<Press<E>>> {
        self.press.borrow().clone()
    }

    /// Whether an entry of the menu that presses `chord` presses it now: not where the
    /// bar runs the entry for that very key, which the handler has just left.
    pub(crate) fn may_press(&self, chord: &Chord) -> bool {
        !matches!(&*self.offered_key.borrow(), Some(OfferedKey::Left(left)) if left == chord)
    }

    /// Whether the bar is offered a key that is the handler's as well: it left the
    /// key, or is given it next.
    pub(crate) fn offers_the_handlers_key(&self) -> bool {
        let offered_key = self.offered_key.borrow();
        matches!(&*offered_key, Some(OfferedKey::Early | OfferedKey::Left(_)))
    }

    fn record(&self, event: E, declined: bool) {
        let before = self
            .key_question
            .replace(Some(KeyQuestion { event, declined }));
        drop(before);
    }

    /// Run `content` with the key as the one it hears. The key before it is put back,
    /// not cleared: an input method can send a second key while the first is inside it
    /// (the character palette does), and a panic out of `content` leaves none behind.
    fn press_content(
        &self,
        event: E,
        composing: bool,
        owed_to_bar: bool,
        content: impl FnOnce(),
    ) -> Rc<Press<E>> {
        let press = Rc::new(Press {
            event,
            composing,
            owed_to_bar,
            key_disposition: Cell::new(KeyDisposition::Nothing),
            answered: Cell::new(false),
            given: RefCell::new(None),
        });
        let _before = PutBack::hold(&self.press, Some(Rc::clone(&press)));
        content();
        press
    }

    fn offer(&self, key: OfferedKey, bar: impl FnOnce() -> bool) -> bool {
        let _before = PutBack::hold(&self.offered_key, Some(key));
        bar()
    }
}

/// A slot set for the length of a call; what it held before is put back on drop.
struct PutBack<'a, T> {
    slot: &'a RefCell<Option<T>>,
    before: Option<T>,
}

impl<'a, T> PutBack<'a, T> {
    fn hold(slot: &'a RefCell<Option<T>>, value: Option<T>) -> Self {
        Self {
            before: slot.replace(value),
            slot,
        }
    }
}

impl<T> Drop for PutBack<'_, T> {
    fn drop(&mut self) {
        let held = self.slot.replace(self.before.take());
        drop(held);
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::EventTime;
    use flui_platform::input::keyboard::{Code, KeyPress};

    use super::*;

    /// What a rig's content does with a key.
    #[derive(Clone, Copy)]
    enum Content {
        /// The input method passes it over.
        Silent,
        /// The input method changes the text.
        Types,
        /// The input method changes the text and hands the key back; the handler
        /// leaves it.
        TypesAndLeaves,
        Takes,
        Leaves,
        /// The handler leaves it, and the bar does not come after.
        Repeats,
        /// The handler is running: it answers later.
        Later,
    }

    /// A route, and who heard which key in what order.
    #[derive(Default)]
    struct Rig {
        route: KeyRoute<u32>,
        log: RefCell<Vec<String>>,
        /// Whether the keys that come are repeats.
        repeats: Cell<bool>,
        /// The key whose answer comes later.
        late: RefCell<Option<Rc<Press<u32>>>>,
    }

    fn event(chord: &Chord) -> KeyEvent {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            chord.key.clone(),
            Code::KeyC,
            EventTime::from_nanos(0),
        )
        .with_modifiers(chord.modifiers)
    }

    impl Rig {
        fn say(&self, what: String) {
            self.log.borrow_mut().push(what);
        }

        fn hear(&self, content: Content) {
            let press = self.route.press().expect("a key is on its way");
            let give = || {
                self.say(format!("handler {}", press.event));
                press.given(&event(&Chord::command("c", false)))
            };
            match content {
                Content::Silent => {}
                Content::Types => press.used(),
                Content::TypesAndLeaves => {
                    press.used();
                    assert!(give(), "the bar comes after the handler");
                    assert!(!press.left(), "the question is still open");
                }
                Content::Takes => {
                    give();
                }
                Content::Repeats => assert!(!give(), "the bar was not owed it"),
                Content::Leaves => {
                    give();
                    assert!(!press.left(), "the question is still open");
                }
                Content::Later => {
                    give();
                    *self.late.borrow_mut() = Some(press);
                }
            }
        }

        fn ask_as(
            &self,
            key: u32,
            current: u32,
            kind: KeyKind,
            composing: bool,
            content: Content,
            bar: bool,
        ) -> bool {
            self.route.key_equivalent(
                KeyEquivalent {
                    event: key,
                    kind,
                    repeats: self.repeats.get(),
                    composing,
                },
                Some(&current),
                || self.hear(content),
                |key| {
                    self.say(format!("bar {key}"));
                    bar
                },
            )
        }

        fn ask(&self, key: u32, content: Content, bar: bool) -> bool {
            self.ask_as(key, key, KeyKind::Plain, false, content, bar)
        }

        fn down(&self, key: u32) {
            self.route
                .key_down(key, false, || self.say(format!("down {key}")));
        }

        fn heard(&self) -> Vec<String> {
            self.log.take()
        }
    }

    #[test]
    fn the_bar_hears_what_the_content_left() {
        let rig = Rig::default();
        for (key, (content, bar, answer, heard)) in (1..).zip([
            (Content::Takes, true, true, vec!["handler"]),
            (Content::Leaves, true, true, vec!["handler", "bar"]),
            (Content::Leaves, false, false, vec!["handler", "bar"]),
            (Content::Types, true, true, vec![]),
            (Content::TypesAndLeaves, true, true, vec!["handler", "bar"]),
            (Content::Silent, true, true, vec!["bar"]),
            (Content::Silent, false, false, vec!["bar"]),
        ]) {
            assert_eq!(rig.ask(key, content, bar), answer, "key {key}");
            let heard: Vec<_> = heard.iter().map(|who| format!("{who} {key}")).collect();
            assert_eq!(rig.heard(), heard, "key {key}");
            assert!(rig.route.press().is_none(), "no key stays behind");
        }
    }

    /// A key inside a composition that the input method says nothing about is its own.
    #[test]
    fn an_open_composition_keeps_its_keys_from_the_bar() {
        let rig = Rig::default();
        assert!(rig.ask_as(1, 1, KeyKind::Plain, true, Content::Silent, true));
        assert_eq!(rig.heard(), [""; 0]);
        assert!(rig.ask_as(2, 2, KeyKind::Plain, true, Content::Leaves, true));
        assert_eq!(rig.heard(), ["handler 2", "bar 2"]);
    }

    /// AppKit sends a key nobody took as `keyDown:` with the same event, and may ask
    /// about it once more: the content hears it once.
    #[test]
    fn a_key_left_by_all_is_heard_once() {
        let rig = Rig::default();
        assert!(!rig.ask(1, Content::Leaves, false));
        assert!(!rig.ask(1, Content::Takes, true), "the answer stands");
        rig.down(1);
        assert_eq!(rig.heard(), ["handler 1", "bar 1"]);
        rig.down(2);
        assert_eq!(rig.heard(), ["down 2"], "another key is heard");
        assert!(rig.ask(3, Content::Takes, true));
        assert!(rig.ask(3, Content::Leaves, false), "a yes stands too");
        assert_eq!(rig.heard(), ["handler 3"]);
    }

    /// Command-period comes again as Escape while it is still the event at hand.
    #[test]
    fn the_second_key_of_one_press_is_not_the_contents() {
        let rig = Rig::default();
        assert!(!rig.ask(1, Content::Leaves, false));
        assert!(!rig.ask_as(2, 1, KeyKind::Plain, false, Content::Takes, true));
        assert_eq!(rig.heard(), ["handler 1", "bar 1"]);
        assert!(rig.ask(3, Content::Takes, true));
        assert_eq!(
            rig.heard(),
            ["handler 3"],
            "the next press is the content's"
        );
    }

    /// An input method asks about a key of its own while it has the one at hand, which
    /// nobody declined.
    #[test]
    fn a_key_asked_about_inside_another_is_heard() {
        let rig = Rig::default();
        let taken = rig.route.key_equivalent(
            KeyEquivalent {
                event: 1,
                kind: KeyKind::Plain,
                repeats: false,
                composing: false,
            },
            Some(&1),
            || assert!(rig.ask_as(2, 1, KeyKind::Plain, false, Content::Takes, true)),
            |_| false,
        );
        assert!(!taken, "nobody took the first");
        assert_eq!(rig.heard(), ["handler 2"]);
    }

    /// Fn-E opens the emoji of the Edit menu; an input method would type an "e".
    #[test]
    fn a_key_held_with_fn_is_offered_to_the_bar_first() {
        let rig = Rig::default();
        assert!(rig.ask_as(1, 1, KeyKind::HeldWithFn, false, Content::Types, true));
        assert_eq!(rig.heard(), ["bar 1"]);
        assert!(!rig.ask_as(2, 2, KeyKind::HeldWithFn, false, Content::Leaves, false));
        assert_eq!(rig.heard(), ["bar 2", "handler 2"], "and is offered once");
    }

    /// A binding that does not repeat takes the first press and leaves the repeats: the
    /// menu bar would quit the application for a key held a moment too long.
    #[test]
    fn the_repeats_of_a_key_the_content_took_are_not_the_bars() {
        let rig = Rig::default();
        assert!(rig.ask(1, Content::Takes, true));
        rig.repeats.set(true);
        assert!(rig.ask(2, Content::Repeats, true));
        assert!(rig.ask(3, Content::Repeats, true));
        assert_eq!(rig.heard(), ["handler 1", "handler 2", "handler 3"]);
        rig.repeats.set(false);
        assert!(rig.ask(4, Content::Leaves, true));
        rig.repeats.set(true);
        assert!(rig.ask(5, Content::Leaves, true));
        let heard = rig.heard();
        assert_eq!(heard, ["handler 4", "bar 4", "handler 5", "bar 5"]);
    }

    /// The handler takes a key and runs a loop of its own, where the key's release
    /// comes: that the release is left says nothing about the press.
    #[test]
    fn a_release_during_a_key_does_not_answer_for_it() {
        let rig = Rig::default();
        let taken = rig.route.key_equivalent(
            KeyEquivalent {
                event: 1,
                kind: KeyKind::Plain,
                repeats: false,
                composing: false,
            },
            Some(&1),
            || {
                let press = rig.route.press().expect("a key is on its way");
                let down = event(&Chord::command("w", false));
                let mut up = down.clone();
                up.state = KeyState::Up;
                assert!(!press.given(&up), "a release before the press");
                assert!(press.given(&down));
                assert!(!press.given(&up), "and one after it");
                assert!(!press.given(&down), "or another key");
            },
            |_| panic!("the content took the key"),
        );
        assert!(taken);
    }

    #[test]
    fn an_arrow_is_not_held_with_fn() {
        assert_eq!(KeyKind::of(true, "e"), KeyKind::HeldWithFn);
        assert_eq!(KeyKind::of(true, "\u{F700}"), KeyKind::Plain);
        assert_eq!(KeyKind::of(false, "e"), KeyKind::Plain);
    }

    /// A key that waits behind the running handler is the view's until the handler
    /// answered; the bar is offered it then.
    #[test]
    fn a_late_answer_offers_the_key_late() {
        let rig = Rig::default();
        assert!(rig.ask(1, Content::Later, true));
        assert_eq!(rig.heard(), ["handler 1"], "the bar waits");
        let press = rig.late.take().expect("the key waits");
        assert!(
            press.left(),
            "the question was answered: the caller offers it"
        );
        rig.route.offer_late(&press, |key| {
            assert!(!rig.route.may_press(&Chord::command("c", false)));
            assert!(rig.route.offers_the_handlers_key());
            rig.say(format!("bar {key}"));
            true
        });
        assert_eq!(rig.heard(), ["bar 1"]);
        assert!(rig.route.may_press(&Chord::command("c", false)));
    }

    /// The bar runs Copy for the Command-C the handler left: Copy presses nothing, as
    /// the handler would hear the key twice. With another key of the user's choice,
    /// chosen from the menu, or for a key the handler never got, it presses.
    #[test]
    fn an_entry_presses_no_key_the_handler_just_left() {
        let copy = Chord::command("c", false);
        let route = KeyRoute::<u32>::default();
        let presses = |key: u32, given: Option<&Chord>| {
            let pressed = Cell::new(false);
            let ran = route.key_equivalent(
                KeyEquivalent {
                    event: key,
                    kind: KeyKind::Plain,
                    repeats: false,
                    composing: false,
                },
                None,
                || {
                    if let Some(given) = given {
                        let press = route.press().expect("a key is on its way");
                        press.given(&event(given));
                        press.left();
                    }
                },
                |_| {
                    pressed.set(route.may_press(&copy));
                    true
                },
            );
            assert!(ran);
            pressed.get()
        };
        assert!(route.may_press(&copy), "chosen from the menu");
        assert!(!presses(1, Some(&copy)));
        assert!(
            !presses(2, Some(&Chord::command("C", false))),
            "a letter Caps Lock wrote large"
        );
        let locked = Chord {
            modifiers: Modifiers::META | Modifiers::CAPS_LOCK,
            ..Chord::command("C", false)
        };
        assert!(!presses(5, Some(&locked)), "Caps Lock as a modifier");
        assert!(
            presses(3, Some(&Chord::command("c", true))),
            "the user's key"
        );
        assert!(presses(4, None), "the input method passed it over");
        assert!(route.may_press(&copy), "the offer is over");
        assert!(!route.offers_the_handlers_key());
    }

    /// A key held with Fn comes to the bar first and to the handler next; one that an
    /// input method passed over never does.
    #[test]
    fn the_bar_knows_whether_the_handler_has_the_key_too() {
        let route = KeyRoute::<u32>::default();
        let offers = |event, kind| {
            let is_the_handlers = Cell::new(None);
            let key = KeyEquivalent {
                event,
                kind,
                repeats: false,
                composing: false,
            };
            route.key_equivalent(
                key,
                None,
                || {},
                |_| {
                    is_the_handlers.set(Some(route.offers_the_handlers_key()));
                    true
                },
            );
            is_the_handlers.get()
        };
        assert_eq!(offers(1, KeyKind::HeldWithFn), Some(true));
        assert_eq!(offers(2, KeyKind::Plain), Some(false));
    }

    /// One key an input method binds to two commands is given once.
    #[test]
    fn a_key_with_two_commands_is_one_key() {
        let route = KeyRoute::<u32>::default();
        route.key_down(1, false, || {
            let press = route.press().expect("a key is on its way");
            assert!(!press.was_given());
            assert!(
                !press.given(&event(&Chord::command("c", false))),
                "no bar after a key that AppKit asked nothing about"
            );
            assert!(press.was_given());
            press.left();
            assert!(press.was_given());
        });
    }

    /// The character palette sends a key while another is inside the input method, and
    /// a panic leaves none behind.
    #[test]
    fn a_nested_key_puts_the_outer_one_back() {
        let route = KeyRoute::<u32>::default();
        let current = || route.press().map(|press| press.event);
        route.key_down(1, false, || {
            route.key_down(2, false, || assert_eq!(current(), Some(2)));
            assert_eq!(current(), Some(1));
            let caught = flui_foundation::panic::catch(|| {
                route.key_down(3, false, || panic!("the handler"));
            });
            assert!(caught.is_err());
            assert_eq!(current(), Some(1));
        });
        assert_eq!(current(), None);
    }
}
