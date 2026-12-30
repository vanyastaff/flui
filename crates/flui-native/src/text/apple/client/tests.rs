//! The `NSTextInputClient` verbs over a field's store, and the host
//! operations around AppKit's input context, on the reference store.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Bounds, Point, Size};
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    CommitGate, Composition, CompositionEnd, EditCommand, LockGrant, PointMode, PressTarget,
    RangeRect, Selection, SelectionUi, TextStore, TextStoreError, TextStoreHost,
    TextStoreHostError, TextStoreObserver, TextStoreRead, TextStoreStatus,
    commit_composition_in_place,
};
use flui_testing::text_store_kit::InMemoryTextStore;

use super::super::secure_input::SecureHold;
use super::super::selection_rects::SelectionRect;
use crate::input::apple::ios_keys::KeyboardField;
use crate::text::mirror_host::MirrorHost;

use super::{DocumentChange, InputContext, MarkedText, TextClient, Typed};

/// The input method's context as the client reaches it: the calls it got,
/// what the input method does when told to discard its marked text, and
/// macOS's secure event input, held through [`SecureHold`] as the AppKit
/// context holds it.
struct Context {
    discards: Cell<usize>,
    invalidations: Cell<usize>,
    /// How many times focus moved off the field the context served.
    fields_left: Cell<usize>,
    /// How many times the input method was asked for the field's geometry
    /// again.
    geometry_queries: Cell<usize>,
    on_discard: RefCell<Option<Box<dyn Fn()>>>,
    /// Each status the client told, in order.
    statuses: RefCell<Vec<Option<TextStoreStatus>>>,
    /// Each application change the client told, in order.
    changes: RefCell<Vec<DocumentChange>>,
    will_changes: RefCell<Vec<DocumentChange>>,
    on_will_change: RefCell<Option<Box<dyn Fn()>>>,
    /// What the input method does when told of an application change.
    on_change: RefCell<Option<Box<dyn Fn()>>>,
    on_field: RefCell<Option<Box<dyn Fn()>>>,
    on_drop: Option<Box<dyn Fn()>>,
    secure: SecureHold<Box<dyn Fn(bool) -> bool>>,
    /// The holds on secure event input the client has taken and not given
    /// back.
    secure_holds: Rc<Cell<isize>>,
    /// Whether the view's window has resigned key status.
    resigned: Cell<bool>,
    /// Whether the system refuses the next change of secure event input.
    refuse_secure: Rc<Cell<bool>>,
}

impl Default for Context {
    fn default() -> Self {
        let secure_holds = Rc::new(Cell::new(0_isize));
        let refuse_secure = Rc::new(Cell::new(false));
        let change: Box<dyn Fn(bool) -> bool> = Box::new({
            let holds = Rc::clone(&secure_holds);
            let refuse = Rc::clone(&refuse_secure);
            move |secure| {
                if refuse.replace(false) {
                    return false;
                }
                let count = holds.get() + if secure { 1 } else { -1 };
                assert!(count >= 0, "a hold was given back that was never taken");
                holds.set(count);
                true
            }
        });
        Self {
            discards: Cell::new(0),
            invalidations: Cell::new(0),
            fields_left: Cell::new(0),
            geometry_queries: Cell::new(0),
            on_discard: RefCell::new(None),
            statuses: RefCell::new(Vec::new()),
            changes: RefCell::new(Vec::new()),
            will_changes: RefCell::new(Vec::new()),
            on_will_change: RefCell::new(None),
            on_change: RefCell::new(None),
            on_field: RefCell::new(None),
            on_drop: None,
            secure: SecureHold::new(change),
            secure_holds,
            resigned: Cell::new(false),
            refuse_secure,
        }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        if let Some(on_drop) = self.on_drop.take() {
            on_drop();
        }
    }
}

impl InputContext for Context {
    fn discard_marked_text(&self) {
        self.discards.set(self.discards.get() + 1);
        let answer = self.on_discard.borrow_mut().take();
        if let Some(answer) = answer {
            answer();
        }
    }

    fn invalidate_character_coordinates(&self) {
        self.invalidations.set(self.invalidations.get() + 1);
    }

    fn field_changed(&self, status: Option<TextStoreStatus>) {
        let answer = self.on_field.borrow_mut().take();
        if let Some(answer) = answer {
            answer();
        }
        self.statuses.borrow_mut().push(status);
        let wanted = status.is_some_and(|status| status.protected) && !self.resigned.get();
        self.secure.sync(wanted);
    }

    fn document_changed(&self, change: DocumentChange, marked_text: MarkedText) {
        if marked_text == MarkedText::Discard {
            self.discard_marked_text();
        }
        self.changes.borrow_mut().push(change);
        let answer = self.on_change.borrow_mut().take();
        if let Some(answer) = answer {
            answer();
        }
    }

    fn document_will_change(&self, change: DocumentChange) {
        self.will_changes.borrow_mut().push(change);
        let answer = self.on_will_change.borrow_mut().take();
        if let Some(answer) = answer {
            answer();
        }
    }

    fn field_left(&self) {
        self.fields_left.set(self.fields_left.get() + 1);
    }

    fn geometry_changed(&self) {
        self.geometry_queries.set(self.geometry_queries.get() + 1);
    }
}

fn span(start: usize, end: usize) -> Utf16Range {
    Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(end)).expect("an ordered span")
}

fn caret(at: usize) -> Selection {
    Selection::collapsed(Utf16Offset::new(at))
}

fn composing(range: Utf16Range) -> Composition {
    Composition {
        range,
        hides_caret: false,
    }
}

/// A client bound to a fresh context, serving `store`.
fn serving<S: TextStore + 'static>(store: &Rc<S>) -> (Rc<TextClient>, Rc<Context>) {
    let client = TextClient::new();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    client.focus_store(Some(Rc::clone(store) as Rc<dyn TextStore>));
    (client, context)
}

fn as_store(store: &Rc<InMemoryTextStore>) -> Rc<dyn TextStore> {
    Rc::clone(store) as Rc<dyn TextStore>
}

#[test]
fn kana_composed_then_converted_is_committed_in_the_field() {
    let store = InMemoryTextStore::new("ab");
    let (client, _) = serving(&store);

    client.set_marked_text("に".into(), span(1, 1), None);
    assert_eq!(store.text(), "abに");
    assert_eq!(store.composition(), Some(composing(span(2, 3))));
    assert_eq!(store.selection(), caret(3));
    assert!(
        !client.reports_key_release(),
        "the press went to the input method"
    );

    client.set_marked_text("にほん".into(), span(3, 3), None);
    assert_eq!(
        store.text(),
        "abにほん",
        "the composition is replaced, not appended to"
    );
    assert_eq!(client.marked_range(), Some(span(2, 5)));

    client.insert_text("日本".into(), None);
    assert_eq!(store.text(), "ab日本");
    assert_eq!(store.composition(), None);
    assert_eq!(store.selection(), caret(4));
    assert_eq!(client.marked_range(), None);
    assert!(client.reports_key_release());
}

/// The client says whether the keyboard holds marked text, from the call that
/// set it to the one that ended it, so a change of the field's traits can
/// wait for the composition instead of reloading the keyboard under it.
#[test]
fn the_client_knows_while_the_keyboard_composes() {
    let store = InMemoryTextStore::new("ab");
    let (client, _) = serving(&store);
    assert!(!client.composes());
    client.set_marked_text("か".into(), span(1, 1), None);
    assert!(client.composes());
    client.unmark_text();
    assert!(!client.composes());
    client.set_marked_text("か".into(), span(1, 1), None);
    client.insert_text("火".into(), None);
    assert!(!client.composes());
}

#[test]
fn an_edit_replaces_the_range_appkit_names() {
    struct Case {
        name: &'static str,
        field: &'static str,
        text: &'static str,
        replacement: Option<Utf16Range>,
        expected: &'static str,
    }
    let cases = [
        Case {
            // Press-and-hold `e`, then pick `é`: AppKit replaces the `e`.
            name: "an accent replaces the letter it was held on",
            field: "cafe",
            text: "é",
            replacement: Some(span(3, 4)),
            expected: "café",
        },
        Case {
            name: "no range inserts at the caret",
            field: "cafe",
            text: "!",
            replacement: None,
            expected: "cafe!",
        },
        Case {
            name: "a range past the end is clamped to the document",
            field: "cafe",
            text: "s",
            replacement: Some(span(9, 12)),
            expected: "cafes",
        },
        // "a😀b" is units [a, D83D, DE00, b].
        Case {
            name: "a range ending inside a pair deletes the whole pair",
            field: "a😀b",
            text: "",
            replacement: Some(span(1, 2)),
            expected: "ab",
        },
        Case {
            name: "a range starting inside a pair deletes the whole pair",
            field: "a😀b",
            text: "",
            replacement: Some(span(2, 3)),
            expected: "ab",
        },
        Case {
            name: "a collapsed range inside a pair inserts before the pair",
            field: "a😀b",
            text: "x",
            replacement: Some(span(2, 2)),
            expected: "ax😀b",
        },
    ];
    for case in cases {
        let store = InMemoryTextStore::new(case.field);
        let (client, _) = serving(&store);
        client.insert_text(case.text.into(), case.replacement);
        assert_eq!(store.text(), case.expected, "{}", case.name);
    }
}

/// A composition whose replacement range splits a surrogate pair replaces the
/// whole pair and is marked over what it inserted; a protected field widens
/// the same way, though its text is never read.
#[test]
fn a_split_pair_is_replaced_whole_by_a_composition_and_in_a_protected_field() {
    // "a😀b" is units [a, D83D, DE00, b].
    let store = InMemoryTextStore::new("a😀b");
    let (client, _) = serving(&store);
    client.set_marked_text("か".into(), span(1, 1), Some(span(2, 3)));
    assert_eq!(store.text(), "aかb");
    assert_eq!(store.composition(), Some(composing(span(1, 2))));
    assert_eq!(store.selection(), caret(2));

    let protected = InMemoryTextStore::new("a😀b");
    protected.set_protected(true);
    let (client, _) = serving(&protected);
    client.insert_text(String::new(), Some(span(1, 2)));
    assert_eq!(protected.text(), "ab");
}

#[test]
fn a_reconversion_reads_the_field_as_it_stands() {
    let store = InMemoryTextStore::new("hello");
    let (client, _) = serving(&store);

    assert_eq!(client.selected_range(), Some(span(5, 5)));
    assert_eq!(
        client.substring(span(1, 3)),
        Some(("el".to_owned(), span(1, 3)))
    );
    assert_eq!(
        client.substring(span(3, 40)),
        Some(("lo".to_owned(), span(3, 5))),
        "the range answered is the one that exists"
    );
    let (bounds, range) = client
        .first_rect(Some(span(1, 2)))
        .expect("a laid-out field");
    assert_eq!(range, span(1, 2));
    assert_eq!(bounds.origin.x, InMemoryTextStore::ADVANCE);
    assert_eq!(
        client.character_index(Point::new(InMemoryTextStore::ADVANCE * 2.0 + 1.0, 5.0)),
        Some(Utf16Offset::new(2))
    );

    store.set_protected(true);
    assert_eq!(
        client.substring(span(0, 2)),
        None,
        "a password is not read out"
    );
}

#[test]
fn the_candidate_window_follows_the_composition() {
    let store = InMemoryTextStore::new("ab");
    let (client, context) = serving(&store);
    let focused = context.invalidations.get();
    client.set_marked_text("か".into(), span(1, 1), None);

    let (_, range) = client.first_rect(None).expect("a laid-out field");
    assert_eq!(range, span(2, 3), "an unnamed range is the composition");

    store.screen_moved();
    assert_eq!(context.invalidations.get(), focused + 1);
}

#[test]
fn completing_a_composition_makes_appkit_forget_its_marked_text() {
    // The input method either commits its marked text when told to discard
    // it, or drops it and leaves the store composing.
    for commits in [true, false] {
        let store = InMemoryTextStore::new("");
        let (client, context) = serving(&store);
        client.set_marked_text("にほん".into(), span(3, 3), None);
        if commits {
            let client = Rc::downgrade(&client);
            *context.on_discard.borrow_mut() = Some(Box::new(move || {
                if let Some(client) = client.upgrade() {
                    client.unmark_text();
                }
            }));
        }

        let end = client.complete_composition(&as_store(&store));

        assert_eq!(context.discards.get(), 1, "commits: {commits}");
        let expected = if commits {
            CompositionEnd::Committed
        } else {
            CompositionEnd::Abandoned
        };
        assert_eq!(end, Ok(expected), "commits: {commits}");
        if !commits {
            // What the presentation does with `Abandoned`.
            let _ = commit_composition_in_place(&*store, drop);
        }
        assert_eq!(store.composition(), None, "commits: {commits}");
        assert_eq!(store.text(), "にほん", "commits: {commits}");
        // The Enter that follows commits nothing a second time.
        client.insert_text(String::new(), None);
        assert_eq!(store.text(), "にほん", "commits: {commits}");
    }
}

#[test]
fn an_application_edit_ending_the_composition_ends_appkits() {
    let store = InMemoryTextStore::new("ab");
    let (client, context) = serving(&store);
    client.set_marked_text("にほん".into(), span(3, 3), None);

    store.app_replace(span(0, 5), "x");

    assert_eq!(store.composition(), None);
    assert_eq!(context.discards.get(), 1);
    assert!(client.reports_key_release());
}

#[test]
fn an_application_edit_beside_the_composition_keeps_it() {
    let store = InMemoryTextStore::new("ab");
    let (client, context) = serving(&store);
    client.set_marked_text("に".into(), span(1, 1), None);

    store.app_replace(span(0, 1), "");

    assert_eq!(store.composition(), Some(composing(span(1, 2))));
    assert_eq!(context.discards.get(), 0);
}

#[test]
fn a_field_losing_focus_keeps_what_was_composed_in_it() {
    let first = InMemoryTextStore::new("");
    let second = InMemoryTextStore::new("");
    let (client, context) = serving(&first);
    client.set_marked_text("にほん".into(), span(3, 3), None);

    client.focus_store(Some(as_store(&second)));

    assert_eq!(context.discards.get(), 1);
    assert_eq!(first.text(), "にほん");
    assert_eq!(first.composition(), None, "committed in place");
    client.insert_text("x".into(), None);
    assert_eq!(second.text(), "x");
    assert_eq!(first.text(), "にほん");
}

#[test]
fn an_edit_inside_a_frame_waits_for_it_instead_of_being_dropped() {
    let store = InMemoryTextStore::new("");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    let (client, _) = serving(&store);

    gate.set_open(false);
    client.insert_text("a".into(), None);
    assert_eq!(store.text(), "", "the frame transaction holds the edit");

    gate.set_open(true);
    store.run_deferred_grants();
    assert_eq!(store.text(), "a");
}

/// `selectedRange` and `markedRange` answered with nothing tell the input
/// method that the field is gone: a run loop nested in a turn, where the
/// store grants no lock, gets the ranges of the last lock, whoever made the
/// change it saw.
#[test]
fn the_ranges_are_answered_while_the_field_grants_no_lock() {
    let store = InMemoryTextStore::new("one");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    gate.set_open(false);
    let (client, _) = serving(&store);
    assert_eq!(client.selected_range(), None, "nothing was read yet");
    gate.set_open(true);
    client.insert_text("s".into(), None);
    let ranges = || {
        (
            client.selected_range(),
            client.marked_range(),
            client.document_len().map(Utf16Offset::get),
        )
    };
    let refused = || {
        gate.set_open(false);
        assert_eq!(client.substring(span(0, 1)), None, "the lock is refused");
        let answered = ranges();
        gate.set_open(true);
        answered
    };

    assert_eq!(
        refused(),
        (Some(span(4, 4)), None, Some(4)),
        "after an edit"
    );
    client.set_marked_text("か".into(), span(1, 1), None);
    assert_eq!(
        refused(),
        (Some(span(5, 5)), Some(span(4, 5)), Some(5)),
        "while the keyboard composes"
    );
    store.app_replace(span(0, 5), "ab");
    assert_eq!(
        refused(),
        (Some(span(2, 2)), None, Some(2)),
        "after the application's edit"
    );
    store.app_select(caret(1));
    assert_eq!(
        refused(),
        (Some(span(1, 1)), None, Some(2)),
        "after its selection"
    );

    let other = InMemoryTextStore::new("other");
    client.focus_store(Some(as_store(&other)));
    assert_eq!(
        ranges(),
        (Some(span(5, 5)), None, Some(5)),
        "another field's ranges are its own"
    );
    client.focus_store(None);
    assert_eq!(ranges(), (None, None, None), "no field, no ranges");
}

/// AppKit and UIKit count UTF-16 units and may name half of an emoji, which
/// the store refuses: every answer and every edit is about the whole of it.
#[test]
fn half_an_emoji_names_the_whole_of_it() {
    let store = InMemoryTextStore::new("a😀b");
    let (client, _) = serving(&store);

    assert_eq!(
        client.substring(span(2, 3)),
        Some(("😀".into(), span(1, 3)))
    );
    assert_eq!(
        client.substring(span(0, 2)),
        Some(("a😀".into(), span(0, 3)))
    );
    let (bounds, range) = client
        .first_rect(Some(span(2, 4)))
        .expect("a laid-out field");
    assert_eq!(
        (bounds.origin.x, range),
        (InMemoryTextStore::ADVANCE, span(1, 4))
    );
    assert_eq!(client.selection_rects(span(2, 3)).len(), 1);
    client.select(span(2, 4));
    assert_eq!(client.selected_range(), Some(span(1, 4)));
    client.replace(span(2, 3), "-".into());
    assert_eq!(store.text(), "a-b");
}

/// UIKit's text interactions walk the document a unit at a time: a step that
/// would stand between the halves of an emoji goes on to its far side.
#[test]
fn a_step_over_an_emoji_takes_the_whole_of_it() {
    for protected in [false, true] {
        let store = InMemoryTextStore::new("a😀b");
        store.set_protected(protected);
        let (client, _) = serving(&store);
        for (from, by, to) in [
            (0, 1, Some(1)),
            (1, 1, Some(3)),
            (3, 1, Some(4)),
            (4, 1, None),
            (3, -1, Some(1)),
            (4, -2, Some(1)),
            (0, 2, Some(3)),
            (0, -1, None),
            (1, 0, Some(1)),
            (4, isize::MAX, None),
            (4, isize::MIN, None),
        ] {
            assert_eq!(
                client.moved(Utf16Offset::new(from), by),
                to.map(Utf16Offset::new),
                "{from} by {by}, protected={protected}"
            );
        }
        client.focus_store(None);
        assert_eq!(client.moved(Utf16Offset::ZERO, 1), None, "no field");
    }
}

#[test]
fn focus_moved_by_the_input_method_waits_for_its_call_to_return() {
    let first = InMemoryTextStore::new("");
    let (client, context) = serving(&first);
    client.set_marked_text("か".into(), span(1, 1), None);
    let inner = Rc::downgrade(&client);
    *context.on_discard.borrow_mut() = Some(Box::new(move || {
        if let Some(client) = inner.upgrade() {
            client.insert_text("火".into(), None);
            // The commit's application code moves focus away.
            client.focus_store(None);
            assert!(client.takes_key_presses(), "applied once this call returns");
        }
    }));

    assert_eq!(
        client.complete_composition(&as_store(&first)),
        Ok(CompositionEnd::Committed)
    );
    assert_eq!(first.text(), "火");
    assert!(!client.takes_key_presses());
}

#[test]
fn a_retired_client_reaches_neither_appkit_nor_the_field() {
    let store = InMemoryTextStore::new("ab");
    let (client, context) = serving(&store);
    client.set_marked_text("か".into(), span(1, 1), None);
    client.retire();
    assert_eq!(store.composition(), None, "committed where it stands");

    assert!(matches!(
        client.complete_composition(&as_store(&store)),
        Err(TextStoreHostError::Unsupported(_))
    ));
    client.insert_text("x".into(), None);
    assert_eq!(store.text(), "abか");
    assert_eq!(context.discards.get(), 0);
    assert!(!client.takes_key_presses());
}

#[test]
fn completing_another_fields_composition_is_refused() {
    let focused = InMemoryTextStore::new("");
    let other = InMemoryTextStore::new("");
    let (client, _) = serving(&focused);
    assert_eq!(
        client.complete_composition(&as_store(&other)),
        Err(TextStoreHostError::NotFocused)
    );
}

/// Secure event input is held exactly while a protected field has focus:
/// taken as it gains focus or becomes protected, given back as it loses
/// either, and given back when the view goes, never twice.
#[test]
fn a_protected_field_holds_secure_input_while_it_has_focus() {
    let password = InMemoryTextStore::new("");
    password.set_protected(true);
    let plain = InMemoryTextStore::new("");
    let (client, context) = serving(&password);
    assert_eq!(
        context.secure_holds.get(),
        1,
        "a protected field took focus"
    );

    client.focus_store(Some(as_store(&plain)));
    assert_eq!(context.secure_holds.get(), 0, "a plain field took focus");

    plain.set_protected(true);
    assert_eq!(
        context.secure_holds.get(),
        1,
        "the focused field became protected"
    );
    plain.set_protected(false);
    assert_eq!(
        context.secure_holds.get(),
        0,
        "the focused field stopped being protected"
    );

    client.focus_store(Some(as_store(&password)));
    client.focus_store(Some(as_store(&password)));
    assert_eq!(
        context.secure_holds.get(),
        1,
        "focus given twice holds once"
    );
    client.focus_store(None);
    assert_eq!(context.secure_holds.get(), 0, "focus left");

    client.focus_store(Some(as_store(&password)));
    client.retire();
    client.retire();
    assert_eq!(context.secure_holds.get(), 0, "the view went");
    password.set_protected(false);
    password.set_protected(true);
    assert_eq!(
        context.secure_holds.get(),
        0,
        "a retired client takes nothing"
    );
}

/// Focus leaving a field commits its composition in place; a field that
/// refuses the edit is reported once, and focus still moves.
#[test]
fn a_field_refusing_the_commit_on_blur_is_reported_once() {
    let field = Rc::new(crate::text::refusal::read_only::ReadOnlyField::default());
    let (client, _context) = serving(&field);
    let reports = crate::text::refusal::reports_in(|| client.focus_store(None));
    assert_eq!(reports, 1, "the refusal is reported once");
    assert!(
        MirrorHost::focused(&*client).is_none(),
        "focus moved anyway"
    );
}

/// A field focused before the view exists is held once the view binds, and
/// a hold the system refused is not given back.
#[test]
fn secure_input_follows_the_bind_and_the_systems_refusal() {
    let password = InMemoryTextStore::new("");
    password.set_protected(true);
    let client = TextClient::new();
    client.focus_store(Some(as_store(&password)));
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    assert_eq!(context.secure_holds.get(), 1, "held once the view bound");

    client.focus_store(None);
    context.refuse_secure.set(true);
    client.focus_store(Some(as_store(&password)));
    assert_eq!(context.secure_holds.get(), 0, "the system refused the hold");
    client.focus_store(None);
    assert_eq!(context.secure_holds.get(), 0, "nothing to give back");
}

/// The hold follows the window's key status: another application's keyboard
/// utilities work while this window is in the background.
#[test]
fn secure_input_is_given_back_while_the_window_is_not_key() {
    let password = InMemoryTextStore::new("");
    password.set_protected(true);
    let (client, context) = serving(&password);
    assert_eq!(context.secure_holds.get(), 1);

    context.resigned.set(true);
    client.key_window_changed();
    assert_eq!(context.secure_holds.get(), 0, "the window resigned key");
    password.set_protected(false);
    password.set_protected(true);
    assert_eq!(
        context.secure_holds.get(),
        0,
        "no hold outside the key window"
    );

    context.resigned.set(false);
    client.key_window_changed();
    assert_eq!(context.secure_holds.get(), 1, "the window became key again");
}

/// Application code may reenter the host from a status or lock request.
struct ReentrantStore {
    inner: Rc<InMemoryTextStore>,
    on_status: RefCell<Option<Box<dyn FnOnce()>>>,
    on_read: RefCell<Option<Box<dyn FnOnce()>>>,
    on_write: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl TextStore for ReentrantStore {
    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }

    fn status(&self) -> TextStoreStatus {
        let on_status = self.on_status.borrow_mut().take();
        if let Some(on_status) = on_status {
            on_status();
        }
        self.inner.status()
    }

    fn request_lock(
        &self,
        grant: flui_platform::text::store::LockGrant,
        timing: flui_platform::text::store::LockTiming,
    ) -> Result<flui_platform::text::store::LockOutcome, flui_platform::text::store::TextStoreError>
    {
        if matches!(&grant, flui_platform::text::store::LockGrant::Read(_)) {
            let on_read = self.on_read.borrow_mut().take();
            if let Some(on_read) = on_read {
                on_read();
            }
        } else {
            let on_write = self.on_write.borrow_mut().take();
            if let Some(on_write) = on_write {
                on_write();
            }
        }
        self.inner.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.inner.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.inner.set_observer(observer);
    }
}

#[test]
fn a_focus_moved_by_a_status_query_is_held_for() {
    let password = InMemoryTextStore::new("");
    password.set_protected(true);
    let client = TextClient::new();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let plain = Rc::new(ReentrantStore {
        inner: InMemoryTextStore::new(""),
        on_read: RefCell::new(None),
        on_write: RefCell::new(None),
        on_status: RefCell::new(Some(Box::new({
            let client = Rc::clone(&client);
            let password = as_store(&password);
            move || client.focus_store(Some(password))
        }))),
    });

    client.focus_store(Some(Rc::clone(&plain) as Rc<dyn TextStore>));
    assert_eq!(
        context.secure_holds.get(),
        1,
        "the protected field the status query focused is held"
    );
    client.focus_store(None);
    assert_eq!(context.secure_holds.get(), 0);
}

/// The input method hears of the application's edits, text and selection
/// apart, and never of its own: UIKit drops its marked text when told the
/// document changed under it, so an edit it made itself must not be told
/// back.
#[test]
fn the_input_method_hears_the_applications_edits_and_not_its_own() {
    let store = InMemoryTextStore::new("ab");
    store.app_select(caret(2));
    let (client, context) = serving(&store);

    client.set_marked_text("か".to_owned(), span(1, 1), None);
    client.insert_text("漢".to_owned(), None);
    client.replace(span(0, 1), "A".to_owned());
    client.select(span(1, 1));
    client.unmark_text();
    assert_eq!(store.text(), "Ab漢");
    assert_eq!(
        *context.changes.borrow(),
        [],
        "the input method's own edits are not told back"
    );

    store.app_replace(span(0, 1), "x");
    assert_eq!(
        context.changes.borrow().first(),
        Some(&DocumentChange::Text),
        "an application's edit of the text"
    );
    let told = context.changes.borrow().len();
    store.app_select(caret(0));
    assert_eq!(
        context.changes.borrow()[told..],
        [DocumentChange::Selection],
        "an application's move of the selection alone"
    );

    client.focus_store(None);
    let told = context.changes.borrow().len();
    store.app_replace(span(0, 1), "y");
    assert_eq!(
        context.changes.borrow().len(),
        told,
        "a field without focus is not the input method's"
    );
}

/// An input method that answers an application's edit by editing the field
/// (UIKit committing its marked text) edits it under that notice, and a
/// focus move it causes waits for the notice to return.
#[test]
fn an_edit_answering_the_applications_notice_lands() {
    let store = InMemoryTextStore::new("ab");
    store.app_select(caret(2));
    let other = InMemoryTextStore::new("");
    let (client, context) = serving(&store);
    *context.on_change.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let other = as_store(&other);
        let context = Rc::clone(&context);
        let store = Rc::clone(&store);
        move || {
            client.select(span(2, 2));
            client.insert_text("c".to_owned(), None);
            *context.on_field.borrow_mut() = Some(Box::new({
                let store = Rc::clone(&store);
                move || {
                    assert_eq!(
                        store.text(),
                        "abc",
                        "accepted edits precede the focus transition"
                    );
                }
            }));
            client.focus_store(Some(Rc::clone(&other)));
            assert!(
                client.document_len() == Some(Utf16Offset::new(2)),
                "focus moves only once the notice returns"
            );
        }
    }));
    store.app_select(caret(1));
    assert_eq!(store.text(), "abc");
    assert_eq!(
        client.document_len(),
        Some(Utf16Offset::new(0)),
        "then it moved"
    );
}

/// The field's status reaches the input method as focus, status, binding
/// and retirement change it; `None` once no field has focus.
#[test]
fn the_input_method_is_told_the_fields_status() {
    let password = InMemoryTextStore::new("");
    password.set_protected(true);
    let client = TextClient::new();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    client.focus_store(Some(as_store(&password)));
    password.set_protected(false);
    client.focus_store(None);
    client.focus_store(Some(as_store(&password)));
    client.retire();
    let told = context
        .statuses
        .borrow()
        .iter()
        .map(|status| status.map(|status| status.protected))
        .collect::<Vec<Option<bool>>>();
    assert_eq!(
        told,
        [None, Some(true), Some(false), None, Some(false), None],
        "bind, focus, status, focus left, focus, retirement"
    );
}

/// UIKit's verbs beyond AppKit's: a replacement and a selection clamped to
/// the document, and the document's length.
#[test]
fn uikit_replaces_selects_and_measures_the_field() {
    let store = InMemoryTextStore::new("old cat");
    store.app_select(caret(7));
    let (client, _context) = serving(&store);
    assert_eq!(client.document_len(), Some(Utf16Offset::new(7)));
    client.replace(span(0, 3), "the".to_owned());
    assert_eq!(store.text(), "the cat");
    client.replace(span(4, 99), "dog".to_owned());
    assert_eq!(store.text(), "the dog");
    client.select(span(4, 99));
    assert_eq!(
        store.selection(),
        Selection {
            anchor: Utf16Offset::new(4),
            active: Utf16Offset::new(7),
        }
    );
    let advance = InMemoryTextStore::ADVANCE;
    let line = InMemoryTextStore::LINE_HEIGHT;
    assert_eq!(
        client.selection_rects(span(4, 99)),
        vec![SelectionRect {
            bounds: Bounds::new(
                Point::new(4.0 * advance, 0.0),
                Size::new(3.0 * advance, line)
            ),
            direction: TextDirection::Ltr,
            contains_start: true,
            contains_end: true,
        }],
        "the selection's one line, clamped to the document"
    );
    assert_eq!(
        client.caret_rect(Utf16Offset::new(99)),
        Some(Bounds::new(
            Point::new(7.0 * advance, 0.0),
            Size::new(0.0, line)
        )),
        "the caret at the end, clamped to the document"
    );
    assert_eq!(
        client.press_target_at(Point::new(advance, line / 2.0)),
        Some(PressTarget::Field)
    );
    assert_eq!(
        client.press_target_at(Point::new(8.0 * advance, line / 2.0)),
        Some(PressTarget::Nothing),
        "past the field's box"
    );
    client.focus_store(None);
    assert_eq!(client.document_len(), None, "no field has focus");
    assert_eq!(client.selection_rects(span(0, 3)), Vec::new());
    assert_eq!(client.caret_rect(Utf16Offset::ZERO), None);
    assert_eq!(
        client.press_target_at(Point::new(advance, line / 2.0)),
        None
    );
}

#[test]
fn uikit_ranges_keep_supplementary_scalars_whole() {
    for protected in [false, true] {
        for (text, at, backward, expected) in [
            ("😀", 0, false, span(0, 2)),
            ("😀", 2, true, span(0, 2)),
            ("😀", 1, false, span(0, 2)),
            ("😀", 1, true, span(0, 0)),
            ("😀", 9, true, span(0, 2)),
            ("a😀b", 1, false, span(1, 3)),
            ("a😀b", 3, true, span(1, 3)),
            ("a😀b", 2, false, span(1, 3)),
            ("a", 0, false, span(0, 1)),
            ("a", 1, true, span(0, 1)),
            ("\n\0", 0, false, span(0, 1)),
            ("\n\0", 2, true, span(1, 2)),
            ("", 0, false, span(0, 0)),
            ("a", 0, true, span(0, 0)),
            ("a", 1, false, span(1, 1)),
        ] {
            let store = InMemoryTextStore::new(text);
            store.set_protected(protected);
            let (client, _) = serving(&store);
            let range = client.extended_range(Utf16Offset::new(at), backward);
            assert_eq!(range, Some(expected), "{text:?}, {at}, backward={backward}");
            assert_eq!(
                client.substring(expected).is_some(),
                !protected,
                "only a plain field exposes text"
            );
        }
        let advance = InMemoryTextStore::ADVANCE;
        for (text, point, expected) in [
            ("😀x", Point::new(advance * 0.25, 1.0), Some(span(0, 2))),
            ("😀x", Point::new(advance * 0.75, 1.0), Some(span(0, 2))),
            ("ab", Point::new(advance * 0.25, 1.0), Some(span(0, 1))),
            ("ab", Point::new(advance * 0.75, 1.0), Some(span(0, 1))),
            ("ab", Point::new(advance * 1.25, 1.0), Some(span(1, 2))),
            ("ab", Point::new(advance * 1.75, 1.0), Some(span(1, 2))),
            ("ab", Point::new(-1.0, 1.0), None),
            ("ab", Point::new(advance * 2.0, 1.0), None),
            ("ab", Point::new(1.0, -1.0), None),
            ("", Point::new(0.0, 1.0), None),
        ] {
            let store = InMemoryTextStore::new(text);
            store.set_protected(protected);
            let (client, _) = serving(&store);
            assert_eq!(
                client.character_range_at_point(point),
                expected,
                "{text:?}, {point:?}, protected={protected}"
            );
        }
        let store = InMemoryTextStore::new("😀x");
        let (client, _) = serving(&store);
        assert_eq!(
            client.character_index(Point::new(advance * 0.75, 1.0)),
            Some(Utf16Offset::new(2)),
            "nearest caret remains a distinct query"
        );
        client.focus_store(None);
        assert_eq!(client.extended_range(Utf16Offset::ZERO, false), None);
    }
}

#[test]
fn point_derived_ranges_stay_with_the_queried_field() {
    let store = Rc::new(ReentrantStore {
        inner: InMemoryTextStore::new("😀x"),
        on_status: RefCell::new(None),
        on_read: RefCell::new(None),
        on_write: RefCell::new(None),
    });
    let other = InMemoryTextStore::new("other");
    let (client, _) = serving(&store);
    *store.on_read.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let other = as_store(&other);
        move || client.focus_store(Some(other))
    }));
    assert_eq!(
        client.character_range_at_point(Point::new(1.0, 1.0)),
        Some(span(0, 2))
    );
    assert_eq!(
        client.document_len(),
        Some(Utf16Offset::new(5)),
        "then focus moves"
    );
}

#[test]
fn a_failing_point_read_delivers_reentrant_focus_and_keeps_its_first_failure() {
    let store = Rc::new(ReentrantStore {
        inner: InMemoryTextStore::new("😀x"),
        on_status: RefCell::new(None),
        on_read: RefCell::new(None),
        on_write: RefCell::new(None),
    });
    let other = InMemoryTextStore::new("other");
    let latest = InMemoryTextStore::new("latest");
    latest.set_protected(true);
    let (client, context) = serving(&store);
    *store.on_read.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let other = as_store(&other);
        move || {
            client.focus_store(Some(other));
            panic!("first point read failure");
        }
    }));
    *context.on_field.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let latest = as_store(&latest);
        move || {
            client.focus_store(Some(Rc::clone(&latest)));
            panic!("later focus notice failure");
        }
    }));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.character_range_at_point(Point::new(1.0, 1.0))
    }))
    .expect_err("the first read failure propagates after cleanup");
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"first point read failure")
    );
    assert_eq!(
        context.secure_holds.get(),
        1,
        "the newest protected focus was delivered before returning"
    );
    client.insert_text("!".to_owned(), None);
    assert!(
        latest.text().contains('!'),
        "the next operation uses the newest field"
    );
}

#[test]
fn failing_store_calls_deliver_focus_before_the_next_edit() {
    #[derive(Debug, Clone, Copy)]
    enum Call {
        Status,
        Edit,
        Complete,
    }

    let mut failed = Vec::new();
    for (call, competing) in [
        (Call::Status, false),
        (Call::Edit, false),
        (Call::Complete, false),
        (Call::Status, true),
        (Call::Edit, true),
        (Call::Complete, true),
    ] {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let store = Rc::new(ReentrantStore {
                inner: InMemoryTextStore::new("old"),
                on_status: RefCell::new(None),
                on_read: RefCell::new(None),
                on_write: RefCell::new(None),
            });
            let other = InMemoryTextStore::new("other");
            let _ = other
                .request_lock(
                    flui_platform::text::store::LockGrant::read_write(|session| {
                        session
                            .set_composition(Some(composing(span(0, 5))))
                            .unwrap();
                    }),
                    flui_platform::text::store::LockTiming::Sync,
                )
                .unwrap();
            let latest = InMemoryTextStore::new("latest");
            let (client, context) = serving(&store);
            let completion_deferred = Rc::new(Cell::new(false));
            let interrupt: Box<dyn FnOnce()> = Box::new({
                let client = Rc::clone(&client);
                let other = as_store(&other);
                let completion_deferred = Rc::clone(&completion_deferred);
                move || {
                    client.focus_store(Some(Rc::clone(&other)));
                    completion_deferred.set(matches!(
                        client.complete_composition(&other),
                        Ok(CompositionEnd::Deferred)
                    ));
                    panic!("first store call failure");
                }
            });
            match call {
                Call::Status => *store.on_status.borrow_mut() = Some(interrupt),
                Call::Edit => *store.on_write.borrow_mut() = Some(interrupt),
                Call::Complete => *store.on_read.borrow_mut() = Some(interrupt),
            }
            *context.on_field.borrow_mut() = Some(Box::new({
                let client = Rc::clone(&client);
                let latest = as_store(&latest);
                move || {
                    client.focus_store(Some(Rc::clone(&latest)));
                    assert!(!competing, "later focus notice failure");
                }
            }));
            let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match call {
                Call::Status => client.key_window_changed(),
                Call::Edit => client.insert_text("discarded".to_owned(), None),
                Call::Complete => {
                    let store: Rc<dyn TextStore> = Rc::clone(&store) as Rc<dyn TextStore>;
                    let _ = client.complete_composition(&store);
                }
            }))
            .expect_err("the store failure propagates after accepted work finishes");
            assert_eq!(
                failure.downcast_ref::<&str>(),
                Some(&"first store call failure")
            );
            assert!(
                completion_deferred.get(),
                "{call:?}: completion was accepted"
            );

            // No query or fixture operation may drain pending focus first.
            client.insert_text("!".to_owned(), None);
            assert_eq!(store.inner.text(), "old", "{call:?}");
            assert_eq!(other.text(), "other", "{call:?}");
            assert_eq!(latest.text(), "latest!", "{call:?}");
            assert_eq!(
                other.composition(),
                None,
                "the accepted completion finished"
            );
        }));
        if outcome.is_err() {
            failed.push((call, competing));
        }
    }
    assert!(failed.is_empty(), "failed store-call rows: {failed:?}");
}

#[test]
fn a_queued_completion_keeps_newer_focus_after_older_requests() {
    let mut failed = Vec::new();
    for fail_read in [false, true] {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let store = Rc::new(ReentrantStore {
                inner: InMemoryTextStore::new("a"),
                on_status: RefCell::new(None),
                on_read: RefCell::new(None),
                on_write: RefCell::new(None),
            });
            let other = InMemoryTextStore::new("b");
            let latest = InMemoryTextStore::new("c");
            let (client, context) = serving(&store);
            *context.on_change.borrow_mut() = Some(Box::new({
                let client = Rc::clone(&client);
                let field = Rc::clone(&store);
                let other = as_store(&other);
                let latest = as_store(&latest);
                move || {
                    let store: Rc<dyn TextStore> = Rc::clone(&field) as Rc<dyn TextStore>;
                    assert_eq!(
                        client.complete_composition(&store),
                        Ok(CompositionEnd::Deferred)
                    );
                    client.focus_store(Some(Rc::clone(&other)));
                    // The next read of the field is the queued completion's.
                    *field.on_read.borrow_mut() = Some(Box::new({
                        let client = Rc::clone(&client);
                        let latest = Rc::clone(&latest);
                        move || {
                            client.focus_store(Some(latest));
                            assert!(!fail_read, "queued completion read failure");
                        }
                    }));
                }
            }));
            *context.on_field.borrow_mut() = Some(Box::new(move || {
                assert!(!fail_read, "later queued focus notice failure");
            }));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                store.inner.app_replace(span(0, 1), "A");
            }));
            if fail_read {
                let failure = result.expect_err("the queued read failure propagates");
                assert_eq!(
                    failure.downcast_ref::<&str>(),
                    Some(&"queued completion read failure")
                );
            } else {
                result.expect("the completion and focus requests succeed");
            }
            // The next edit, before any query, witnesses the final focus.
            client.insert_text("!".to_owned(), None);
            assert_eq!(store.inner.text(), "A");
            assert_eq!(other.text(), "b");
            assert_eq!(latest.text(), "c!");
        }));
        if outcome.is_err() {
            failed.push(fail_read);
        }
    }
    assert!(
        failed.is_empty(),
        "failed queued-completion rows: {failed:?}"
    );
}

#[test]
fn a_queued_completion_finishes_after_its_read_panics_without_moving_focus() {
    for fail_fallback in [false, true] {
        let store = Rc::new(ReentrantStore {
            inner: InMemoryTextStore::new(""),
            on_status: RefCell::new(None),
            on_read: RefCell::new(None),
            on_write: RefCell::new(None),
        });
        let (client, context) = serving(&store);
        client.set_marked_text("a".to_owned(), span(1, 1), None);
        let accepted = Rc::new(Cell::new(false));
        let fallback_attempted = Rc::new(Cell::new(false));
        *context.on_change.borrow_mut() = Some(Box::new({
            let client = Rc::clone(&client);
            let store = Rc::clone(&store);
            let accepted = Rc::clone(&accepted);
            let fallback_attempted = Rc::clone(&fallback_attempted);
            move || {
                let target: Rc<dyn TextStore> = Rc::clone(&store) as Rc<dyn TextStore>;
                accepted.set(matches!(
                    client.complete_composition(&target),
                    Ok(CompositionEnd::Deferred)
                ));
                *store.on_read.borrow_mut() =
                    Some(Box::new(|| panic!("unanswered completion read")));
                *store.on_write.borrow_mut() = Some(Box::new({
                    let fallback_attempted = Rc::clone(&fallback_attempted);
                    move || {
                        fallback_attempted.set(true);
                        assert!(!fail_fallback, "later fallback request failure");
                    }
                }));
            }
        }));
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.inner.app_select(caret(0));
        }))
        .expect_err("the queued read failure propagates after completion");
        assert_eq!(
            failure.downcast_ref::<&str>(),
            Some(&"unanswered completion read")
        );
        assert!(
            accepted.get(),
            "the notice transferred completion to the host"
        );
        assert!(
            fallback_attempted.get(),
            "a failed platform read still attempts fallback"
        );
        // This fixture accessor only borrows the document: no host/frame pump.
        assert_eq!(
            store.inner.composition(),
            fail_fallback.then_some(composing(span(0, 1))),
            "only a failed fallback request may leave composition for a later edit"
        );
        client.insert_text("!".to_owned(), Some(span(0, 0)));
        assert_eq!(
            store.inner.text(),
            "!a",
            "the next operation remains healthy"
        );
    }
}

/// A lone line break from the keyboard is the Return key, which the field
/// answers as a press; any other text, a line break inside it included, is
/// inserted.
#[test]
fn a_lone_line_break_is_the_return_key() {
    let store = InMemoryTextStore::new("");
    let (client, _context) = serving(&store);
    for (typed, answer, text) in [
        ("a", Typed::Inserted, "a"),
        ("\n", Typed::Return, "a"),
        ("b\nc", Typed::Inserted, "ab\nc"),
        ("\n\n", Typed::Inserted, "ab\nc\n\n"),
    ] {
        assert_eq!(client.type_text(typed.to_owned()), answer, "{typed:?}");
        assert_eq!(store.text(), text, "{typed:?}");
    }
}

/// The line break of the Enter that ended a composition is dropped; the
/// text it committed and what is typed after it are not.
#[test]
fn a_key_that_ends_a_composition_types_nothing_else() {
    let store = InMemoryTextStore::new("");
    let (client, _context) = serving(&store);
    let enter = |state| {
        KeyEvent::new(
            state,
            Key::Named(NamedKey::Enter),
            Code::Enter,
            EventTime::from_nanos(1),
        )
    };
    let given = |state| {
        let mut key = client.typing_key.borrow_mut();
        key.given(40, &enter(state), KeyboardField::Composing);
    };
    given(KeyState::Down(KeyPress::First));
    for (typed, answer, text) in [
        ("´", Typed::Inserted, "´"),
        ("\n", Typed::Dropped, "´"),
        ("\n", Typed::Dropped, "´"),
    ] {
        assert_eq!(client.type_text(typed.to_owned()), answer, "{typed:?}");
        assert_eq!(store.text(), text, "{typed:?}");
    }
    given(KeyState::Up);
    assert_eq!(client.type_text("\n".to_owned()), Typed::Return);
}

/// A synchronous keyboard callback cannot publish an older field after a
/// focus move or retirement it requested itself.
#[test]
fn a_field_notice_finishes_before_its_reentrant_focus_change() {
    for retire in [false, true] {
        let plain = InMemoryTextStore::new("");
        let password = InMemoryTextStore::new("");
        password.set_protected(true);
        let (client, context) = serving(&plain);
        *context.on_field.borrow_mut() = Some(Box::new({
            let client = Rc::clone(&client);
            move || {
                if retire {
                    client.retire();
                } else {
                    client.focus_store(None);
                }
            }
        }));
        client.focus_store(Some(as_store(&password)));
        assert_eq!(context.secure_holds.get(), 0, "retire={retire}");
        assert_eq!(client.document_len(), None);
    }
}

/// Work accepted inside a notice is drained even when that notice fails;
/// a second failing notice cannot replace the original panic.
#[test]
fn a_panicking_document_notice_still_delivers_accepted_work() {
    let store = InMemoryTextStore::new("ab");
    let other = InMemoryTextStore::new("next");
    let (client, context) = serving(&store);
    *context.on_change.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let other = as_store(&other);
        let context = Rc::clone(&context);
        move || {
            client.insert_text("x".to_owned(), None);
            client.focus_store(Some(Rc::clone(&other)));
            *context.on_field.borrow_mut() = Some(Box::new(|| panic!("later field notice")));
            panic!("first document notice");
        }
    }));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.app_select(caret(1));
    }));
    let failure = failure.expect_err("the first notice must propagate");
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"first document notice")
    );
    assert_eq!(client.document_len(), Some(Utf16Offset::new(4)));
    client.insert_text("!".to_owned(), None);
    assert!(other.text().contains('!'), "the next operation works");
}

#[test]
fn retirement_releases_the_store_even_when_the_keyboard_panics() {
    let store = InMemoryTextStore::new("ab");
    let (client, context) = serving(&store);
    *context.on_field.borrow_mut() = Some(Box::new(|| panic!("retirement notice")));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| client.retire()));
    assert!(failure.is_err());
    assert_eq!(client.document_len(), None, "no retained retired field");
    let notices = context.changes.borrow().len();
    store.app_select(caret(1));
    assert_eq!(context.changes.borrow().len(), notices, "observer detached");
    client.retire();
}

#[test]
fn rebinding_gives_the_previous_context_its_secure_hold_back() {
    for refused_release in [false, true] {
        let password = InMemoryTextStore::new("");
        password.set_protected(true);
        let (client, previous) = serving(&password);
        let previous_holds = Rc::clone(&previous.secure_holds);
        previous.refuse_secure.set(refused_release);
        drop(previous); // The client owns the previous context's last reference.
        let next = Rc::new(Context::default());
        client.bind(Rc::clone(&next) as Rc<dyn InputContext>);
        assert_eq!(previous_holds.get(), 0, "refused_release={refused_release}");
        assert_eq!(next.secure_holds.get(), 1);
        client.retire();
        assert_eq!(next.secure_holds.get(), 0);
    }
}

#[test]
fn retirement_delivers_a_completion_accepted_inside_a_notice() {
    let store = InMemoryTextStore::new("ab");
    let (client, context) = serving(&store);
    client.set_marked_text("x".to_owned(), span(1, 1), None);
    *context.on_change.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let store = as_store(&store);
        move || {
            assert_eq!(
                client.complete_composition(&store),
                Ok(CompositionEnd::Deferred)
            );
            client.retire();
            panic!("notice after accepted completion");
        }
    }));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.app_select(caret(0));
    }));
    assert!(failure.is_err());
    assert_eq!(
        store.composition(),
        None,
        "accepted completion committed in place"
    );
    assert_eq!(client.document_len(), None);
}

#[test]
fn a_replaced_context_can_drop_with_reentry_and_a_panic() {
    let password = InMemoryTextStore::new("");
    password.set_protected(true);
    let client = TextClient::new();
    let dropped = Rc::new(Cell::new(false));
    let mut previous = Context::default();
    previous.on_drop = Some(Box::new({
        let client = Rc::downgrade(&client);
        let dropped = Rc::clone(&dropped);
        move || {
            client.upgrade().expect("live client").focus_store(None);
            dropped.set(true);
            panic!("replaced context drop");
        }
    }));
    client.bind(Rc::new(previous) as Rc<dyn InputContext>);
    client.focus_store(Some(as_store(&password)));
    let next = Rc::new(Context::default());
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.bind(Rc::clone(&next) as Rc<dyn InputContext>);
    }));
    let failure = failure.expect_err("drop failure propagated");
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"replaced context drop")
    );
    assert!(dropped.get());
    assert_eq!(client.document_len(), None);
    assert_eq!(next.secure_holds.get(), 0);
    client.focus_store(Some(as_store(&password)));
    assert_eq!(next.secure_holds.get(), 1, "the next operation works");
    client.retire();
}

#[test]
fn application_notices_bracket_the_document_the_keyboard_reads() {
    let store = InMemoryTextStore::new("ab");
    store.app_select(caret(2));
    let (client, context) = serving(&store);
    let documents = Rc::new(RefCell::new(Vec::new()));
    *context.on_will_change.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let documents = Rc::clone(&documents);
        move || {
            documents.borrow_mut().push((
                "will",
                client.substring(span(0, 99)),
                client.selected_range(),
            ));
        }
    }));
    *context.on_change.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let documents = Rc::clone(&documents);
        move || {
            documents.borrow_mut().push((
                "did",
                client.substring(span(0, 99)),
                client.selected_range(),
            ));
        }
    }));
    store.app_replace(span(0, 1), "XYZ");
    assert_eq!(
        *context.will_changes.borrow(),
        [DocumentChange::Text, DocumentChange::Selection]
    );
    assert_eq!(
        *documents.borrow(),
        [
            (
                "will",
                Some(("ab".to_owned(), span(0, 2))),
                Some(span(2, 2))
            ),
            (
                "did",
                Some(("XYZb".to_owned(), span(0, 4))),
                Some(store.selection().range())
            ),
        ]
    );
    context.will_changes.borrow_mut().clear();
    client.select(span(0, 0));
    assert!(
        context.will_changes.borrow().is_empty(),
        "platform edits are not echoed"
    );
}

#[test]
fn a_will_notice_keeps_its_recipient_until_publication_or_retirement() {
    #[derive(Clone, Copy, Debug)]
    enum DuringWill {
        Focus,
        Bind,
        Retire,
    }
    for action in [DuringWill::Focus, DuringWill::Bind, DuringWill::Retire] {
        let store = InMemoryTextStore::new("ab");
        let other = InMemoryTextStore::new("next");
        let (client, context) = serving(&store);
        let replacement = Rc::new(Context::default());
        *context.on_will_change.borrow_mut() = Some(Box::new({
            let client = Rc::clone(&client);
            let other = as_store(&other);
            let replacement = Rc::clone(&replacement);
            move || match action {
                DuringWill::Focus => {
                    client.focus_store(Some(Rc::clone(&other)));
                    assert_eq!(client.document_len(), Some(Utf16Offset::new(2)));
                }
                DuringWill::Bind => client.bind(Rc::clone(&replacement) as Rc<dyn InputContext>),
                DuringWill::Retire => client.retire(),
            }
        }));
        store.app_replace(span(0, 1), "XYZ");
        assert_eq!(store.text(), "XYZb", "published despite {action:?}");
        match action {
            DuringWill::Focus => {
                assert_eq!(
                    *context.will_changes.borrow(),
                    [DocumentChange::Text, DocumentChange::Selection]
                );
                assert_eq!(
                    *context.changes.borrow(),
                    [DocumentChange::Text, DocumentChange::Selection]
                );
                assert_eq!(client.document_len(), Some(Utf16Offset::new(4)));
            }
            DuringWill::Bind | DuringWill::Retire => {
                assert_eq!(*context.will_changes.borrow(), [DocumentChange::Text]);
                assert!(context.changes.borrow().is_empty(), "superseded recipient");
                assert!(
                    replacement.changes.borrow().is_empty(),
                    "new recipient had no Will"
                );
                if matches!(action, DuringWill::Retire) {
                    assert_eq!(client.document_len(), None);
                }
            }
        }
    }
}

#[test]
fn a_will_failure_still_publishes_and_preserves_its_first_failure() {
    let store = InMemoryTextStore::new("ab");
    let other = InMemoryTextStore::new("next");
    let (client, context) = serving(&store);
    *context.on_will_change.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        let other = as_store(&other);
        move || {
            client.focus_store(Some(Rc::clone(&other)));
            panic!("first Will failure");
        }
    }));
    *context.on_change.borrow_mut() = Some(Box::new(|| panic!("later Did failure")));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.app_replace(span(0, 1), "XYZ");
    }))
    .expect_err("the Will failure propagates after publication");
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"first Will failure"));
    assert_eq!(store.text(), "XYZb");
    assert_eq!(client.document_len(), Some(Utf16Offset::new(4)));
    client.insert_text("!".to_owned(), None);
    assert!(other.text().contains('!'), "the next operation works");
}

#[test]
fn an_application_commit_with_identical_text_still_ends_marked_text() {
    let store = InMemoryTextStore::new("");
    let (client, context) = serving(&store);
    client.set_marked_text("x".to_owned(), span(1, 1), None);
    assert!(!client.reports_key_release());
    store.app_replace(span(0, 1), "x");
    assert_eq!(store.text(), "x");
    assert_eq!(store.composition(), None);
    assert_eq!(
        *context.will_changes.borrow(),
        [DocumentChange::Composition, DocumentChange::Selection]
    );
    assert_eq!(
        *context.changes.borrow(),
        [DocumentChange::Composition, DocumentChange::Selection]
    );
    assert_eq!(context.discards.get(), 1);
    assert!(client.reports_key_release());
}

/// The reference store as a field that performs the edit commands it is
/// told to enable, running `on_perform` inside the command, as an
/// application's paste handler may move the focus there.
struct FieldWithCommands {
    inner: Rc<InMemoryTextStore>,
    enabled: Vec<EditCommand>,
    performed: RefCell<Vec<EditCommand>>,
    on_perform: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl TextStore for FieldWithCommands {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }

    fn request_lock(
        &self,
        grant: flui_platform::text::store::LockGrant,
        timing: flui_platform::text::store::LockTiming,
    ) -> Result<flui_platform::text::store::LockOutcome, flui_platform::text::store::TextStoreError>
    {
        self.inner.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.inner.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.inner.set_observer(observer);
    }

    fn edit_command_enabled(&self, command: EditCommand) -> bool {
        self.enabled.contains(&command)
    }

    fn perform_edit_command(&self, command: EditCommand) -> bool {
        if !self.enabled.contains(&command) {
            return false;
        }
        self.performed.borrow_mut().push(command);
        let on_perform = self.on_perform.borrow_mut().take();
        if let Some(on_perform) = on_perform {
            on_perform();
        }
        true
    }
}

#[test]
fn uikit_edit_commands_reach_the_focused_field() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    assert_eq!(client.selection_ui(), SelectionUi::Platform);
    assert_eq!(TextClient::new().selection_ui(), SelectionUi::Field);
    assert!(
        !client.edit_command_enabled(EditCommand::Copy),
        "no field has focus"
    );
    assert!(!client.perform_edit_command(EditCommand::Copy));
    assert_eq!(client.focused_would(EditCommand::Copy), None);

    let field = Rc::new(FieldWithCommands {
        inner: InMemoryTextStore::new("abc"),
        enabled: vec![EditCommand::Copy, EditCommand::SelectAll],
        performed: RefCell::new(Vec::new()),
        on_perform: RefCell::new(None),
    });
    client.focus_store(Some(Rc::clone(&field) as Rc<dyn TextStore>));
    assert_eq!(client.focused_would(EditCommand::Copy), Some(true));
    assert_eq!(client.focused_would(EditCommand::Paste), Some(false));
    assert!(client.edit_command_enabled(EditCommand::Copy));
    assert!(!client.edit_command_enabled(EditCommand::Paste));
    assert!(client.perform_edit_command(EditCommand::SelectAll));
    assert!(!client.perform_edit_command(EditCommand::Paste));
    assert_eq!(*field.performed.borrow(), [EditCommand::SelectAll]);

    // A focus move the field's own code asks for inside the command waits
    // for the command to return.
    *field.on_perform.borrow_mut() = Some(Box::new({
        let client = Rc::clone(&client);
        move || {
            client.focus_store(None);
            assert_eq!(
                client.document_len(),
                Some(Utf16Offset::new(3)),
                "the field still has focus inside its command"
            );
        }
    }));
    assert!(client.perform_edit_command(EditCommand::Copy));
    assert_eq!(
        client.document_len(),
        None,
        "the queued focus move ran after it"
    );
}

fn field_with_commands(text: &str) -> Rc<FieldWithCommands> {
    Rc::new(FieldWithCommands {
        inner: InMemoryTextStore::new(text),
        enabled: vec![EditCommand::Paste, EditCommand::SelectAll],
        performed: RefCell::new(Vec::new()),
        on_perform: RefCell::new(None),
    })
}

/// An edit menu UIKit offered over one field never edits the field focus
/// moved to since: the command is refused there, and the context hears once
/// that focus left the field the menu was shown over. A command UIKit never
/// asked about is refused too.
#[test]
fn an_edit_command_reaches_only_the_field_it_was_offered_for() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let first = field_with_commands("one");
    let second = field_with_commands("two");
    client.focus_store(Some(Rc::clone(&first) as Rc<dyn TextStore>));
    assert!(
        !client.perform_edit_command(EditCommand::SelectAll),
        "never offered"
    );

    assert!(client.edit_command_enabled(EditCommand::Paste));
    client.focus_store(Some(Rc::clone(&second) as Rc<dyn TextStore>));
    assert_eq!(context.fields_left.get(), 1, "focus left the first field");
    assert!(
        !client.perform_edit_command(EditCommand::Paste),
        "offered over the first field"
    );
    assert!(first.performed.borrow().is_empty());
    assert!(second.performed.borrow().is_empty());

    assert!(client.edit_command_enabled(EditCommand::Paste));
    assert!(client.perform_edit_command(EditCommand::Paste));
    assert_eq!(*second.performed.borrow(), [EditCommand::Paste]);
    client.focus_store(Some(Rc::clone(&second) as Rc<dyn TextStore>));
    assert_eq!(
        context.fields_left.get(),
        1,
        "the same field again is no move"
    );
}

/// The reference store as a field that keeps the observer it was given when
/// told to drop it, as a store with a publication under way when focus moved
/// still reports through it.
struct FieldKeepingItsObserver {
    inner: Rc<InMemoryTextStore>,
    kept: RefCell<Option<Rc<dyn TextStoreObserver>>>,
}

impl TextStore for FieldKeepingItsObserver {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }

    fn request_lock(
        &self,
        grant: flui_platform::text::store::LockGrant,
        timing: flui_platform::text::store::LockTiming,
    ) -> Result<flui_platform::text::store::LockOutcome, flui_platform::text::store::TextStoreError>
    {
        self.inner.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.inner.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        if let Some(observer) = &observer {
            *self.kept.borrow_mut() = Some(Rc::clone(observer));
        }
        self.inner.set_observer(observer);
    }
}

/// A layout change of the focused field asks the candidate window for its
/// rectangle once (AppKit's `invalidateCharacterCoordinates`); one a field
/// focus moved off still reports asks nothing, nor is its edit the input
/// method's.
#[test]
fn a_layout_change_asks_for_the_geometry_of_the_focused_field_only() {
    let kept = Rc::new(FieldKeepingItsObserver {
        inner: InMemoryTextStore::new("one"),
        kept: RefCell::new(None),
    });
    let (client, context) = serving(&kept);
    let other = InMemoryTextStore::new("two");

    let before = context.invalidations.get();
    kept.inner.screen_moved();
    assert_eq!(context.invalidations.get(), before + 1, "the focused field");

    client.focus_store(Some(as_store(&other)));
    let before = context.invalidations.get();
    let changes = context.changes.borrow().len();
    let observer = kept.kept.borrow().clone().expect("the field was observed");
    observer.layout_changed();
    observer.text_changed(flui_platform::text::store::TextChange {
        start: Utf16Offset::ZERO,
        old_end: Utf16Offset::ZERO,
        new_end: Utf16Offset::ZERO,
    });
    assert_eq!(
        context.invalidations.get(),
        before,
        "a field focus moved off"
    );
    assert_eq!(
        context.changes.borrow().len(),
        changes,
        "nor is its edit the input method's"
    );
    other.screen_moved();
    assert_eq!(
        context.invalidations.get(),
        before + 1,
        "the field focus moved to"
    );
}

/// UIKit's text interaction asks for the field's geometry again when the
/// field itself moves, once per move, and never for a caret move: typing
/// asks nothing. A move while the keyboard holds marked text, or while the
/// interaction's own gesture is under way, is told once, when that ends, so
/// the keyboard is never told the selection changed mid composition.
#[test]
fn a_field_move_asks_for_its_geometry_once_and_never_mid_composition_or_gesture() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let field = Rc::new(FieldKeepingItsObserver {
        inner: InMemoryTextStore::new(""),
        kept: RefCell::new(None),
    });
    client.focus_store(Some(Rc::clone(&field) as Rc<dyn TextStore>));
    let observer = field.kept.borrow().clone().expect("the field was observed");
    let queries = || context.geometry_queries.get();
    let served = queries();

    for text in ["a", "b", "c"] {
        client.insert_text(text.to_owned(), None);
        field.inner.screen_moved();
    }
    assert_eq!(queries(), served, "typing moved the caret, not the field");

    observer.field_moved();
    assert_eq!(queries(), served + 1, "a scroll of the field");

    client.set_marked_text("ni".to_owned(), span(0, 2), None);
    observer.field_moved();
    observer.field_moved();
    assert_eq!(queries(), served + 1, "not while the keyboard composes");
    client.unmark_text();
    assert_eq!(queries(), served + 2, "once, when the composition ended");

    client.set_interacting(true);
    observer.field_moved();
    assert_eq!(
        queries(),
        served + 2,
        "not during the interaction's gesture"
    );
    client.set_interacting(false);
    assert_eq!(queries(), served + 3, "once, when the gesture ended");
    client.set_interacting(false);
    assert_eq!(queries(), served + 3, "a move is told once");
}

/// A focus move from one field to another tells the context of the new
/// field and that the old one was left (UIKit's responder dismisses the edit
/// menu over it), and never that no field is served in between, which would
/// take the keyboard and the interaction down with the input delegate.
#[test]
fn a_focus_move_between_fields_keeps_the_keyboard_and_leaves_the_old_field_once() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let first = InMemoryTextStore::new("one");
    let second = InMemoryTextStore::new("two");
    client.focus_store(Some(as_store(&first)));
    let told = context.statuses.borrow().len();
    client.focus_store(Some(as_store(&second)));
    let since: Vec<Option<TextStoreStatus>> = context.statuses.borrow()[told..].to_vec();
    assert!(!since.is_empty(), "the next field was told");
    assert!(
        since.iter().all(Option::is_some),
        "no field-less moment between the two: {since:?}"
    );
    assert_eq!(
        context.fields_left.get(),
        1,
        "the first field was left once"
    );
}

/// The user may put the keyboard away while the field keeps the page's focus:
/// a tap on the field tells the context of it again.
#[test]
fn a_field_that_asks_for_the_keyboard_is_told_of_again() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let field = InMemoryTextStore::new("one");
    let other = InMemoryTextStore::new("two");
    client.focus_store(Some(as_store(&field)));
    let told = || context.statuses.borrow().len();
    let before = told();
    client.show_keyboard(&as_store(&other));
    assert_eq!(told(), before, "a field without the focus has no say");
    client.show_keyboard(&as_store(&field));
    assert_eq!(told(), before + 1);
    assert!(context.statuses.borrow()[before].is_some());
}

/// A retired client keeps no store alive: the field an edit menu was last
/// offered over is let go with the focused one.
#[test]
fn a_retired_client_lets_go_of_the_field_a_menu_was_offered_over() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let field = field_with_commands("one");
    client.focus_store(Some(Rc::clone(&field) as Rc<dyn TextStore>));
    assert!(client.edit_command_enabled(EditCommand::Paste));
    client.retire();
    assert_eq!(Rc::strong_count(&field), 1, "only the test holds the field");
}

/// The reference store as a field whose geometry reads are refused for lack
/// of layout until `laid_out` is set, as a field typed into before its next
/// frame refuses them.
struct FieldAwaitingLayout {
    inner: Rc<InMemoryTextStore>,
    laid_out: Rc<Cell<bool>>,
}

impl TextStore for FieldAwaitingLayout {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: flui_platform::text::store::LockTiming,
    ) -> Result<flui_platform::text::store::LockOutcome, TextStoreError> {
        let grant = match grant {
            LockGrant::Read(body) => {
                let laid_out = self.laid_out.get();
                LockGrant::read(move |session| body(&AwaitingLayout { session, laid_out }))
            }
            edit @ LockGrant::ReadWrite(_) => edit,
        };
        self.inner.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.inner.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.inner.set_observer(observer);
    }
}

/// A read session of a [`FieldAwaitingLayout`]: its text as it is, its
/// geometry refused with `NoLayout` until it is laid out.
struct AwaitingLayout<'a> {
    session: &'a dyn TextStoreRead,
    laid_out: bool,
}

impl AwaitingLayout<'_> {
    fn laid_out(&self) -> Result<(), TextStoreError> {
        if self.laid_out {
            Ok(())
        } else {
            Err(TextStoreError::NoLayout)
        }
    }
}

impl TextStoreRead for AwaitingLayout<'_> {
    fn document_len(&self) -> Utf16Offset {
        self.session.document_len()
    }

    fn text(&self, range: Utf16Range) -> Result<String, TextStoreError> {
        self.session.text(range)
    }

    fn selection(&self) -> Selection {
        self.session.selection()
    }

    fn composition(&self) -> Option<Composition> {
        self.session.composition()
    }

    fn rect_for_range(&self, range: Utf16Range) -> Result<RangeRect, TextStoreError> {
        self.laid_out()?;
        self.session.rect_for_range(range)
    }

    fn document_bounds(&self) -> Result<Bounds<f64>, TextStoreError> {
        self.laid_out()?;
        self.session.document_bounds()
    }

    fn index_at_point(
        &self,
        point: Point<f64>,
        mode: PointMode,
    ) -> Result<Utf16Offset, TextStoreError> {
        self.laid_out()?;
        self.session.index_at_point(point, mode)
    }

    fn visible_bounds(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
        self.laid_out()?;
        self.session.visible_bounds()
    }
}

/// A geometry read the field refuses for lack of layout (UIKit asking for
/// the caret, the selection or the candidate bar's rectangle right after an
/// `insertText:`) makes the field's next layout notice ask UIKit for its
/// geometry again, once, under the holds a move of the field has: not while
/// the keyboard composes, and once when it stops. A read the field answered
/// owes nothing.
#[test]
fn a_geometry_read_refused_for_lack_of_layout_is_asked_again_once_laid_out() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let field = Rc::new(FieldAwaitingLayout {
        inner: InMemoryTextStore::new("abc"),
        laid_out: Rc::new(Cell::new(true)),
    });
    client.focus_store(Some(Rc::clone(&field) as Rc<dyn TextStore>));
    let queries = || context.geometry_queries.get();
    let served = queries();

    assert!(client.caret_rect(Utf16Offset::ZERO).is_some());
    field.inner.screen_moved();
    assert_eq!(queries(), served, "an answered read owes nothing");

    field.laid_out.set(false);
    assert_eq!(client.caret_rect(Utf16Offset::ZERO), None);
    assert_eq!(client.selection_rects(span(0, 1)), Vec::new());
    assert_eq!(client.first_rect(None), None);
    assert_eq!(queries(), served, "a refusal asks nothing yet");
    field.laid_out.set(true);
    field.inner.screen_moved();
    assert_eq!(queries(), served + 1, "once the layout settles");
    field.inner.screen_moved();
    assert_eq!(queries(), served + 1, "and only once");

    client.set_marked_text("ni".to_owned(), span(0, 2), None);
    field.laid_out.set(false);
    assert_eq!(client.first_rect(None), None);
    field.laid_out.set(true);
    field.inner.screen_moved();
    assert_eq!(queries(), served + 1, "not while the keyboard composes");
    client.unmark_text();
    assert_eq!(queries(), served + 2, "once the composition ended");
}

/// A focus move ends what the client held for the field it left: a UIKit
/// gesture whose `interactionDidEnd:` never comes (focus left mid-gesture)
/// does not hold back the next field's geometry, and a move owed to the old
/// field while the keyboard composed is not told for it on the way out, so
/// the next field's geometry is asked for once.
#[test]
fn a_focus_move_asks_for_the_next_fields_geometry_once_whatever_the_last_one_held() {
    let client = TextClient::for_uikit();
    let context = Rc::new(Context::default());
    client.bind(Rc::clone(&context) as Rc<dyn InputContext>);
    let first = Rc::new(FieldKeepingItsObserver {
        inner: InMemoryTextStore::new("one"),
        kept: RefCell::new(None),
    });
    let second = InMemoryTextStore::new("two");
    let third = InMemoryTextStore::new("three");
    let queries = || context.geometry_queries.get();

    client.focus_store(Some(Rc::clone(&first) as Rc<dyn TextStore>));
    client.set_interacting(true);
    let before = queries();
    client.focus_store(Some(as_store(&second)));
    assert_eq!(
        queries(),
        before + 1,
        "a gesture over the field left holds nothing back"
    );

    client.focus_store(Some(Rc::clone(&first) as Rc<dyn TextStore>));
    let observer = first.kept.borrow().clone().expect("the field was observed");
    client.set_marked_text("ni".to_owned(), span(0, 2), None);
    observer.field_moved();
    let before = queries();
    client.focus_store(Some(as_store(&third)));
    assert_eq!(
        queries(),
        before + 1,
        "the next field's geometry, and nothing for the one left"
    );
}
