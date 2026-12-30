//! `zwp_text_input_v3`'s rules over a field's store, on the reference store.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Bounds, Point};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    Capitalization, CommitGate, Composition, CompositionEnd, Correction, LockGrant, LockOutcome,
    LockTiming, NumberFormat, PressTarget, Selection, TextInputOptions, TextInputPurpose,
    TextStore, TextStoreError, TextStoreHost, TextStoreObserver, TextStoreStatus,
};
use flui_testing::text_store_kit::InMemoryTextStore;
use web_time::Instant;

use crate::text::mirror_host::MirrorHost;
use crate::text::refusal::commit_in_place;

use super::{
    ChangeCause, ContentType, LastWord, MAX_SURROUNDING_BYTES, Pending, Preedit, SentAs,
    Surrounding, TextInputClient, TextInputWire,
};

/// One request the client sent on the wire.
#[derive(Clone, Debug, PartialEq)]
enum Sent {
    Enable,
    Disable,
    Surrounding(Surrounding),
    Cause(ChangeCause),
    Content(ContentType),
    Caret(Bounds<f64>),
    Commit,
}

/// A seat's text input as the client reaches it: what it was sent.
#[derive(Default)]
struct Wire {
    sent: RefCell<Vec<Sent>>,
    commits: Cell<u32>,
    last_word: RefCell<LastWord>,
}

impl Wire {
    fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut *self.sent.borrow_mut())
    }

    /// The surrounding texts sent since the last take, in order.
    fn surroundings(&self) -> Vec<Surrounding> {
        self.take()
            .into_iter()
            .filter_map(|sent| match sent {
                Sent::Surrounding(surrounding) => Some(surrounding),
                _ => None,
            })
            .collect()
    }
}

impl TextInputWire for Wire {
    fn enable(&self) {
        self.sent.borrow_mut().push(Sent::Enable);
    }

    fn enable_resets(&self) -> bool {
        true
    }

    fn disable(&self) {
        self.sent.borrow_mut().push(Sent::Disable);
    }

    fn set_surrounding_text(&self, text: &str, cursor: usize, anchor: usize) {
        self.sent.borrow_mut().push(Sent::Surrounding(Surrounding {
            text: text.to_owned(),
            cursor,
            anchor,
        }));
    }

    fn set_text_change_cause(&self, cause: ChangeCause) {
        self.sent.borrow_mut().push(Sent::Cause(cause));
    }

    fn set_content_type(&self, content: ContentType) {
        self.sent.borrow_mut().push(Sent::Content(content));
    }

    fn set_cursor_rectangle(&self, rect: Bounds<f64>) {
        self.sent.borrow_mut().push(Sent::Caret(rect));
    }

    fn commit(&self) {
        self.commits.set(self.commits.get().wrapping_add(1));
        self.sent.borrow_mut().push(Sent::Commit);
    }

    fn commits(&self) -> u32 {
        self.commits.get()
    }

    fn last_word(&self) -> &RefCell<LastWord> {
        &self.last_word
    }
}

fn span(start: usize, end: usize) -> Utf16Range {
    Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(end)).expect("an ordered span")
}

fn caret(at: usize) -> Selection {
    Selection::collapsed(Utf16Offset::new(at))
}

fn around(text: &str, cursor: usize, anchor: usize) -> Surrounding {
    Surrounding {
        text: text.to_owned(),
        cursor,
        anchor,
    }
}

fn as_store(store: &Rc<InMemoryTextStore>) -> Rc<dyn TextStore> {
    Rc::clone(store) as Rc<dyn TextStore>
}

/// A client serving `store`, with a seat's text input in its window.
fn serving(store: &Rc<InMemoryTextStore>) -> (Rc<TextInputClient>, Rc<Wire>) {
    let client = TextInputClient::new();
    let wire = Rc::new(Wire::default());
    client.focus_store(Some(as_store(store)));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    (client, wire)
}

#[test]
fn a_field_with_a_seat_in_its_window_is_enabled_with_its_state() {
    let store = InMemoryTextStore::new("ab");
    let (_client, wire) = serving(&store);
    let sent = wire.take();
    assert_eq!(sent.first(), Some(&Sent::Enable));
    assert!(sent.contains(&Sent::Content(ContentType {
        hint: ContentType::HINT_COMPLETION | ContentType::HINT_SPELLCHECK,
        purpose: ContentType::NORMAL,
    })));
    assert!(sent.contains(&Sent::Surrounding(around("ab", 2, 2))));
    assert!(sent.iter().any(|sent| matches!(sent, Sent::Caret(_))));
    assert_eq!(
        sent.last(),
        Some(&Sent::Commit),
        "the state is made current"
    );
}

/// A client whose sessions ran out enables no field again: the wire it
/// enabled under the last session is disabled when the seat comes back, and
/// no `enable` follows. Red-check: wrap or saturate the session, and the
/// second `enable` goes out under a session an earlier grant still names.
/// ```diff
/// src/text/linux/text_input.rs
/// -        let Ok(session) = self.sessions.next().map(Session) else {
/// +        let Ok(session) = self.sessions.next().or(Ok::<_, ()>(NonZeroU64::MAX)).map(Session) else {
/// ```
#[test]
fn an_exhausted_session_mint_enables_no_field() {
    let store = InMemoryTextStore::new("ab");
    let client = TextInputClient::new();
    client.sessions.reserve_through(u64::MAX - 1);
    let wire = Rc::new(Wire::default());
    client.focus_store(Some(as_store(&store)));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    assert_eq!(
        wire.take().first(),
        Some(&Sent::Enable),
        "the last session enables"
    );

    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    let sent = wire.take();
    assert!(sent.contains(&Sent::Disable), "the enabled wire is let go");
    assert!(
        !sent.contains(&Sent::Enable),
        "no session is left to enable under"
    );
}

#[test]
fn a_preedit_composes_and_a_commit_replaces_it() {
    let store = InMemoryTextStore::new("ab");
    let (client, wire) = serving(&store);
    let _ = wire.take();

    // "に" is three bytes: a cursor at its end.
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "abに");
    assert_eq!(
        store.composition(),
        Some(Composition {
            range: span(2, 3),
            hides_caret: false,
        })
    );
    assert_eq!(store.selection(), caret(3));
    assert_eq!(
        wire.surroundings(),
        [around("ab", 2, 2)],
        "the preedit is left out of the surrounding text"
    );

    client.preedit(&*wire, Some("にほ".into()), 3, 3);
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "abにほ", "the preedit is replaced");
    assert_eq!(store.selection(), caret(3), "the caret sits after に");

    client.commit_string(&*wire, Some("日本".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "ab日本");
    assert_eq!(store.composition(), None);
    assert_eq!(store.selection(), caret(4));
    let _ = wire.take();
}

#[test]
fn a_done_that_names_no_preedit_clears_it() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("k".into()), -1, -1);
    client.done(&*wire, wire.commits());
    assert_eq!(
        store
            .composition()
            .map(|composition| composition.hides_caret),
        Some(true),
        "a negative cursor hides the caret"
    );
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "");
    assert_eq!(store.composition(), None);
}

#[test]
fn a_deletion_counts_bytes_around_the_selection() {
    struct Case {
        name: &'static str,
        text: &'static str,
        selection: Selection,
        before: u32,
        after: u32,
        expected: &'static str,
        caret: usize,
    }
    let cases = [
        Case {
            name: "ascii before the caret",
            text: "hello",
            selection: caret(5),
            before: 3,
            after: 0,
            expected: "he",
            caret: 2,
        },
        Case {
            name: "a count ending inside a character stops short of it",
            text: "hé",
            selection: caret(2),
            before: 1,
            after: 0,
            expected: "hé",
            caret: 2,
        },
        Case {
            name: "a two-byte character takes two bytes",
            text: "hé",
            selection: caret(2),
            before: 2,
            after: 0,
            expected: "h",
            caret: 1,
        },
        Case {
            name: "a count ending inside a supplementary scalar leaves its pair whole",
            text: "a😀",
            selection: caret(3),
            before: 2,
            after: 0,
            expected: "a😀",
            caret: 3,
        },
        Case {
            name: "both sides of a caret",
            text: "a😀b😀c",
            selection: caret(3),
            before: 4,
            after: 5,
            expected: "ac",
            caret: 1,
        },
        Case {
            name: "around a selection, which stays selected",
            text: "xabcy",
            selection: Selection {
                anchor: Utf16Offset::new(1),
                active: Utf16Offset::new(4),
            },
            before: 1,
            after: 1,
            expected: "abc",
            caret: 0,
        },
        Case {
            name: "counts past the document stop at its ends",
            text: "ab",
            selection: caret(1),
            before: 99,
            after: 99,
            expected: "",
            caret: 0,
        },
    ];
    for case in cases {
        let store = InMemoryTextStore::new(case.text);
        store.app_select(case.selection);
        let (client, wire) = serving(&store);
        client.delete_surrounding(&*wire, case.before, case.after);
        client.done(&*wire, wire.commits());
        assert_eq!(store.text(), case.expected, "{}", case.name);
        assert_eq!(
            store.selection().range().start(),
            Utf16Offset::new(case.caret),
            "{}",
            case.name
        );
    }
}

#[test]
fn a_stale_done_is_applied_and_sends_no_state() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    let stale = wire.commits();
    // The application types: the client sends a newer state the compositor
    // had not seen when it answered.
    store.app_replace(span(0, 0), "a");
    assert!(wire.commits() > stale, "the application edit was told");
    let _ = wire.take();

    client.commit_string(&*wire, Some("b".into()));
    client.done(&*wire, stale);
    assert_eq!(store.text(), "ab", "the commit is not dropped");
    assert_eq!(wire.take(), [], "no state answers a stale done");

    client.done(&*wire, wire.commits());
    assert_eq!(wire.surroundings(), [around("ab", 2, 2)]);
}

#[test]
fn an_application_edit_is_told_as_another_cause() {
    for composing in [false, true] {
        let store = InMemoryTextStore::new("x");
        let (client, wire) = serving(&store);
        if composing {
            client.preedit(&*wire, Some("y".to_owned()), 1, 1);
            client.done(&*wire, wire.commits());
        }
        let _ = wire.take();
        store.app_replace(span(1, if composing { 2 } else { 1 }), "y");
        let sent = wire.take();
        assert!(
            sent.contains(&Sent::Surrounding(around("xy", 2, 2))),
            "composing={composing}"
        );
        assert!(sent.contains(&Sent::Cause(ChangeCause::Other)));
        assert_eq!(sent.last(), Some(&Sent::Commit));
    }
}

#[test]
fn leaving_the_window_resets_the_preedit() {
    let store = InMemoryTextStore::new("a");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("b".into()), 1, 1);
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "ab");

    client.left(&*wire);
    assert_eq!(store.text(), "a", "the preedit's text leaves the field");
    assert_eq!(store.composition(), None);

    // A late event of the left window changes nothing.
    client.commit_string(&*wire, Some("z".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "a");
}

/// Focus leaving a field that refuses to commit its composition in place is
/// reported once, and focus still moves.
#[test]
fn a_field_refusing_the_commit_on_blur_is_reported_once() {
    let client = TextInputClient::new();
    let wire = Rc::new(Wire::default());
    let field: Rc<dyn TextStore> =
        Rc::new(crate::text::refusal::read_only::ReadOnlyField::default());
    client.focus_store(Some(field));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    let reports = crate::text::refusal::reports_in(|| client.focus_store(None));
    assert_eq!(reports, 1, "the refusal is reported once");
    assert!(
        MirrorHost::focused(&*client).is_none(),
        "focus moved anyway"
    );
}

#[test]
fn focus_moved_mid_composition_commits_it_where_it_was() {
    let first = InMemoryTextStore::new("");
    let second = InMemoryTextStore::new("");
    let (client, wire) = serving(&first);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    let _ = wire.take();

    client.focus_store(Some(as_store(&second)));
    assert_eq!(first.text(), "に", "the composed text stays");
    assert_eq!(first.composition(), None);
    let sent = wire.take();
    assert_eq!(
        sent[..3],
        [Sent::Disable, Sent::Commit, Sent::Enable],
        "the input method is reset for the next field"
    );

    client.commit_string(&*wire, Some("x".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(second.text(), "x");
    assert_eq!(first.text(), "に");

    let _ = wire.take();
    client.focus_store(None);
    assert_eq!(wire.take(), [Sent::Disable, Sent::Commit]);
}

#[test]
fn a_protected_field_shows_the_input_method_no_text() {
    let store = InMemoryTextStore::new("secret");
    store.set_protected(true);
    let (_client, wire) = serving(&store);
    let sent = wire.take();
    assert!(sent.contains(&Sent::Content(ContentType {
        hint: ContentType::HINT_HIDDEN_TEXT | ContentType::HINT_SENSITIVE_DATA,
        purpose: ContentType::PASSWORD,
    })));
    assert!(
        !sent.iter().any(|sent| matches!(sent, Sent::Surrounding(_))),
        "{sent:?}"
    );
}

#[test]
fn each_purpose_names_its_content_type() {
    let number = |signed, decimal| TextInputPurpose::Number(NumberFormat { signed, decimal });
    // Prose is completed and corrected; an address or a number is not.
    let prose = ContentType::HINT_COMPLETION | ContentType::HINT_SPELLCHECK;
    for (purpose, hint, expected) in [
        (TextInputPurpose::Text, prose, ContentType::NORMAL),
        (TextInputPurpose::Search, prose, ContentType::NORMAL),
        (TextInputPurpose::Email, 0, ContentType::EMAIL),
        (TextInputPurpose::Url, 0, ContentType::URL),
        (TextInputPurpose::Phone, 0, ContentType::PHONE),
        (number(false, false), 0, ContentType::DIGITS),
        (number(true, false), 0, ContentType::NUMBER),
        (number(false, true), 0, ContentType::NUMBER),
        (number(true, true), 0, ContentType::NUMBER),
    ] {
        let status =
            TextStoreStatus::EDITABLE_SINGLE_LINE.with_text_input(TextInputOptions::new(purpose));
        assert_eq!(
            ContentType::of(status),
            ContentType {
                hint,
                purpose: expected,
            },
            "{purpose:?}"
        );
    }
}

#[test]
fn the_capitalization_and_correction_a_field_asks_for_are_its_hints() {
    let text = TextInputOptions::TEXT.correction(Correction::Off);
    let hint = |options, protected| {
        ContentType::of(
            TextStoreStatus::EDITABLE_SINGLE_LINE
                .with_protected(protected)
                .with_text_input(options),
        )
        .hint
    };
    for (shift, expected) in [
        (Capitalization::None, 0),
        (
            Capitalization::Sentences,
            ContentType::HINT_AUTO_CAPITALIZATION,
        ),
        (Capitalization::Words, ContentType::HINT_TITLECASE),
        (Capitalization::Characters, ContentType::HINT_UPPERCASE),
    ] {
        assert_eq!(
            hint(text.capitalization(shift), false),
            expected,
            "{shift:?}"
        );
    }
    for (correction, expected) in [
        (Correction::Off, 0),
        (Correction::Suggestions, ContentType::HINT_SPELLCHECK),
        (
            Correction::Autocorrect,
            ContentType::HINT_COMPLETION | ContentType::HINT_SPELLCHECK,
        ),
    ] {
        assert_eq!(
            hint(text.correction(correction), false),
            expected,
            "{correction:?}"
        );
    }
    // A password is neither shifted, completed nor corrected.
    let asked = text
        .capitalization(Capitalization::Words)
        .correction(Correction::Autocorrect);
    assert_eq!(
        hint(asked, true),
        ContentType::HINT_HIDDEN_TEXT | ContentType::HINT_SENSITIVE_DATA
    );
    // Nor is a one-time code shown in clear, which is sensitive data.
    assert_eq!(
        hint(
            asked.autofill(flui_platform::text::store::Autofill::OneTimeCode),
            false
        ),
        ContentType::HINT_SENSITIVE_DATA
    );
}

#[test]
fn a_long_document_sends_a_window_around_the_selection() {
    // Three-byte characters, so a cut must land on a character boundary.
    let text = "語".repeat(4000);
    let store = InMemoryTextStore::new(text.clone());
    store.app_select(Selection {
        anchor: Utf16Offset::new(2000),
        active: Utf16Offset::new(1990),
    });
    let (_client, wire) = serving(&store);
    let [surrounding] = wire.surroundings().try_into().expect("one state");
    assert!(surrounding.text.len() <= MAX_SURROUNDING_BYTES);
    assert!(surrounding.text.chars().all(|c| c == '語'));
    assert_eq!(
        surrounding.anchor - surrounding.cursor,
        30,
        "the selection is whole, its active end first"
    );
    let after = surrounding.text.len() - surrounding.anchor;
    assert!(
        surrounding.cursor.abs_diff(after) <= 3,
        "the rest is split evenly: {} before, {after} after",
        surrounding.cursor
    );

    // A selection too long to send is a caret at its active end.
    let store = InMemoryTextStore::new(text);
    store.app_select(Selection {
        anchor: Utf16Offset::new(0),
        active: Utf16Offset::new(4000),
    });
    let (_client, wire) = serving(&store);
    let [surrounding] = wire.surroundings().try_into().expect("one state");
    assert_eq!(surrounding.cursor, surrounding.anchor);
    assert_eq!(surrounding.cursor, surrounding.text.len(), "at the end");
}

#[test]
fn a_completed_composition_stays_and_resets_the_input_method() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    let _ = wire.take();

    let end = client.complete_composition(&as_store(&store));
    assert_eq!(end, Ok(CompositionEnd::Committed));
    assert_eq!(store.text(), "に");
    assert_eq!(store.composition(), None);
    let sent = wire.take();
    assert_eq!(sent.first(), Some(&Sent::Enable));
    assert!(
        sent.contains(&Sent::Content(ContentType::of_store(&*as_store(&store)))),
        "enable resets the content type, which is sent again: {sent:?}"
    );
    assert!(sent.contains(&Sent::Surrounding(around("に", 3, 3))));
}

/// What a [`Balking`] store does with the next request.
#[derive(Clone, Copy, Debug)]
enum Balk {
    /// It refuses it: its queue is full.
    Refuses,
    /// Application code it runs before the grant panics, and the grant is dropped
    /// with the stack.
    Panics,
}

/// The reference store, where one request finds no answer.
struct Balking {
    store: Rc<InMemoryTextStore>,
    next: Cell<Option<Balk>>,
    /// Application code the next request runs first.
    calls: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl TextStore for Balking {
    fn status(&self) -> TextStoreStatus {
        self.store.status()
    }

    fn press_target_at(&self, position: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.store.press_target_at(position)
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        let calls = self.calls.take();
        if let Some(calls) = calls {
            calls();
        }
        match self.next.take() {
            None => self.store.request_lock(grant, timing),
            Some(Balk::Refuses) => Err(TextStoreError::DeferredQueueFull),
            Some(Balk::Panics) => panic!("the application's listener failed"),
        }
    }

    fn run_deferred_grants(&self) -> usize {
        self.store.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.store.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.store.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.store.set_observer(observer);
    }
}

/// A client serving a [`Balking`] store, with a seat's text input in its window.
fn balking() -> (
    Rc<Balking>,
    Rc<dyn TextStore>,
    Rc<TextInputClient>,
    Rc<Wire>,
) {
    let field = Rc::new(Balking {
        store: InMemoryTextStore::new(""),
        next: Cell::new(None),
        calls: RefCell::new(None),
    });
    let served = Rc::clone(&field) as Rc<dyn TextStore>;
    let client = TextInputClient::new();
    let wire = Rc::new(Wire::default());
    client.focus_store(Some(Rc::clone(&served)));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    let _ = wire.take();
    (field, served, client, wire)
}

/// Ask `client` to end the composition in the field, which does as `balk` says.
fn complete_against(balk: Balk, field: &Balking, client: &TextInputClient) {
    let served = MirrorHost::focused(client).expect("a field is served");
    field.next.set(Some(balk));
    let end = catch_unwind(AssertUnwindSafe(|| client.complete_composition(&served)));
    match balk {
        Balk::Refuses => assert_eq!(end.expect("a refusal"), Ok(CompositionEnd::Abandoned)),
        Balk::Panics => assert!(end.is_err(), "the panic reaches the caller"),
    }
}

/// What the input method does next with a word the field no longer composes.
#[derive(Clone, Copy, Debug)]
enum Next {
    /// It closes the word with its text.
    Closes,
    /// It composes on.
    ComposesOn,
    /// Nothing, and the application moves the caret.
    Waits,
}

/// A field that does not take the request to end its composition has it
/// committed in place by whoever asked. The input method still composes the
/// word, and does not write it a second time. It is reset where it composes on,
/// by its next `done`, or before that as the application changes the field; one
/// that closed the word itself has nothing to forget.
#[test]
fn a_word_committed_past_a_refused_completion_stands_once() {
    for balk in [Balk::Refuses, Balk::Panics] {
        for next in [Next::Closes, Next::ComposesOn, Next::Waits] {
            let (field, served, client, wire) = balking();
            client.preedit(&*wire, Some("に".into()), 3, 3);
            client.done(&*wire, wire.commits());
            let _ = wire.take();
            let composed = wire.commits();

            complete_against(balk, &field, &client);
            assert_eq!(wire.take(), [], "the field composes still, {balk:?}");
            commit_in_place(&*served);
            match next {
                Next::Closes => client.commit_string(&*wire, Some("に".into())),
                Next::ComposesOn => client.preedit(&*wire, Some("にほ".into()), 6, 6),
                Next::Waits => field.store.app_select(caret(0)),
            }
            if !matches!(next, Next::Waits) {
                client.done(&*wire, composed);
            }
            let sent = wire.take();
            let enabled = sent.first() == Some(&Sent::Enable);
            assert_eq!(enabled, !matches!(next, Next::Closes), "{balk:?}, {next:?}");
            if enabled {
                assert_eq!(
                    sent.get(1),
                    Some(&Sent::Content(ContentType::of_store(&*served)))
                );
            }
            let at = if matches!(next, Next::Waits) { 0 } else { 3 };
            assert!(sent.contains(&Sent::Surrounding(around("に", at, at))));

            // What the input method sent before it saw the reset closes the word.
            if enabled {
                client.commit_string(&*wire, Some("にほ".into()));
                client.done(&*wire, composed);
            }
            assert_eq!(field.store.text(), "に", "{balk:?}, {next:?}");
            assert_eq!(field.store.composition(), None);

            client.commit_string(&*wire, Some("x".into()));
            client.done(&*wire, wire.commits());
            assert_eq!(field.store.text().chars().count(), 2, "it types on");
        }
    }
}

/// A word the application replaced as it was composed, as a field cleared on send
/// does, is the input method's to forget: it is reset, and does not write the word
/// into the text that took its place.
#[test]
fn a_word_the_application_replaced_is_forgotten() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let (seen, _) = (wire.commits(), wire.take());

    store.app_replace(span(0, 2), "");
    let sent = wire.take();
    assert_eq!(sent.first(), Some(&Sent::Enable), "{sent:?}");
    let resets = sent.iter().filter(|sent| **sent == Sent::Enable).count();
    assert_eq!(resets, 1, "one reset: {sent:?}");
    client.commit_string(&*wire, Some("你".into()));
    client.done(&*wire, seen);
    assert_eq!(store.text(), "");
}

/// A store that refuses the commit in place too keeps the word composing, on
/// both sides: the input method goes on with it, and nothing is lost.
#[test]
fn a_word_no_completion_ended_is_composed_on() {
    for balk in [Balk::Refuses, Balk::Panics] {
        let (field, served, client, wire) = balking();
        client.preedit(&*wire, Some("に".into()), 3, 3);
        client.done(&*wire, wire.commits());
        client.preedit(&*wire, Some("にほ".into()), 6, 6);
        let _ = wire.take();
        complete_against(balk, &field, &client);
        field.next.set(Some(Balk::Refuses));
        commit_in_place(&*served);

        client.done(&*wire, wire.commits());
        assert_eq!(field.store.text(), "にほ", "{balk:?}");
        assert!(field.store.composition().is_some());
        assert!(!wire.take().contains(&Sent::Enable), "no reset, {balk:?}");
    }
}

/// Text typed with no preedit is no part of the composition a completion was to
/// end: a refusal does not cost it.
#[test]
fn text_typed_past_a_refused_completion_is_kept() {
    let (field, served, client, wire) = balking();
    complete_against(Balk::Refuses, &field, &client);
    commit_in_place(&*served);
    client.commit_string(&*wire, Some("a".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(field.store.text(), "a");
}

/// What becomes of the client while a store holds its edits.
#[derive(Clone, Copy, Debug)]
enum Meanwhile {
    Nothing,
    /// Another field takes the focus.
    FocusMoves,
    /// The field loses the focus and takes it back.
    FocusReturns,
    /// The seat leaves the window and comes back.
    SeatReturns,
    /// The field takes another content type.
    StatusChanges,
}

/// What the input method sends while the store holds the end of the composition was
/// made for the text before it: the word is not written after itself, and what is
/// typed after the word is. That holds whatever has the focus once the edits run.
#[test]
fn a_word_sent_while_its_completion_is_held_stands_once() {
    for meanwhile in [
        Meanwhile::Nothing,
        Meanwhile::FocusMoves,
        Meanwhile::FocusReturns,
        Meanwhile::SeatReturns,
        Meanwhile::StatusChanges,
    ] {
        let store = InMemoryTextStore::new("");
        let gate = CommitGate::new();
        store.set_commit_gate(gate.clone());
        let (client, wire) = serving(&store);
        client.preedit(&*wire, Some("に".into()), 3, 3);
        client.done(&*wire, wire.commits());

        gate.set_open(false);
        let end = client.complete_composition(&as_store(&store));
        assert_eq!(end, Ok(CompositionEnd::Abandoned));
        client.preedit(&*wire, Some("にほ".into()), 6, 6);
        client.done(&*wire, wire.commits());
        client.commit_string(&*wire, Some("にほ".into()));
        client.done(&*wire, wire.commits());
        client.commit_string(&*wire, Some("x".into()));
        client.done(&*wire, wire.commits());
        let next = InMemoryTextStore::new("next");
        match meanwhile {
            Meanwhile::Nothing => {}
            Meanwhile::FocusMoves => client.focus_store(Some(as_store(&next))),
            Meanwhile::FocusReturns => {
                client.focus_store(Some(as_store(&next)));
                client.focus_store(Some(as_store(&store)));
            }
            Meanwhile::SeatReturns => {
                assert!(client.left(&*wire));
                client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
            }
            Meanwhile::StatusChanges => {
                store.set_text_input(TextInputOptions::new(TextInputPurpose::Url));
            }
        }
        let _ = wire.take();
        gate.set_open(true);
        let _ = store.run_deferred_grants();
        assert_eq!(store.text(), "にx", "{meanwhile:?}");
        assert_eq!(store.composition(), None, "{meanwhile:?}");
        assert_eq!(next.text(), "next");
        let resets = wire
            .take()
            .iter()
            .filter(|sent| **sent == Sent::Enable)
            .count();
        // The input method closed the word itself, so no reset is owed. The store tells of
        // another content type with the edits, and that one takes a fresh `enable`.
        let owed = usize::from(matches!(meanwhile, Meanwhile::StatusChanges));
        assert_eq!(resets, owed, "{meanwhile:?}");
    }
}

/// A `done` may close a word and open the next. Where the field ended the first
/// itself, only the second is left of it, and it is composed on.
#[test]
fn the_word_after_an_ended_one_is_composed_on() {
    let store = InMemoryTextStore::new("");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());

    gate.set_open(false);
    let _ = client.complete_composition(&as_store(&store));
    client.commit_string(&*wire, Some("你".into()));
    client.preedit(&*wire, Some("h".into()), 1, 1);
    client.done(&*wire, wire.commits());
    gate.set_open(true);
    let _ = store.run_deferred_grants();
    assert_eq!(store.text(), "nih");
    assert_eq!(
        store.composition().map(|composition| composition.range),
        Some(span(2, 3))
    );
    client.commit_string(&*wire, Some("好".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "ni好");
}

/// Text typed after a word that was ended, and sent before the input method saw the
/// reset, is that field's: the text that closes the word is dropped, and no more.
#[test]
fn text_on_its_way_past_an_ended_word_is_kept() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let seen = wire.commits();
    let _ = client.complete_composition(&as_store(&store));
    for text in ["你", "x"] {
        client.commit_string(&*wire, Some(text.into()));
        client.done(&*wire, seen);
    }
    assert_eq!(store.text(), "nix");

    // Its next word the reset makes it forget, so the field shows none of it.
    client.preedit(&*wire, Some("h".into()), 1, 1);
    client.done(&*wire, seen);
    assert_eq!(store.text(), "nix");
    client.preedit(&*wire, Some("h".into()), 1, 1);
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "nixh");
}

/// An input method may take a preedit off the field and send the text it closes the
/// word with after that, in a `done` of its own, as IBus engines do. A word the field
/// ended stands once all the same, and what is typed after it is kept.
#[test]
fn a_word_closed_in_two_steps_past_its_end_stands_once() {
    let sends = |client: &TextInputClient, wire: &Wire, text: Option<&str>, serial| {
        client.commit_string(wire, text.map(str::to_owned));
        client.done(wire, serial);
    };
    // Ended by a completion, which reset the input method.
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let seen = wire.commits();
    let _ = client.complete_composition(&as_store(&store));
    for text in [None, Some("你"), Some("x")] {
        sends(&client, &wire, text, seen);
    }
    assert_eq!(store.text(), "nix");

    // Ended by the application, past a completion that was refused: the first step
    // finds that out, and sends the reset.
    let (field, served, client, wire) = balking();
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let (seen, _) = (wire.commits(), wire.take());
    complete_against(Balk::Refuses, &field, &client);
    commit_in_place(&*served);
    sends(&client, &wire, None, seen);
    assert_eq!(wire.take().first(), Some(&Sent::Enable), "it is reset");
    for text in ["你", "x"] {
        sends(&client, &wire, Some(text), seen);
    }
    assert_eq!(field.store.text(), "nix");

    // Its completion, both steps and what follows are held by the store.
    let store = InMemoryTextStore::new("");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    gate.set_open(false);
    let _ = client.complete_composition(&as_store(&store));
    for text in [None, Some("你"), Some("x")] {
        sends(&client, &wire, text, wire.commits());
    }
    gate.set_open(true);
    let _ = store.run_deferred_grants();
    assert_eq!(store.text(), "nix");
}

/// A completion asked for between two words has none to end, and the store may hold it
/// until the input method composes the next: that one is composed on, with no reset.
#[test]
fn a_completion_held_between_words_leaves_the_next_one_alone() {
    let store = InMemoryTextStore::new("");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    let (client, wire) = serving(&store);
    client.done(&*wire, wire.commits());
    gate.set_open(false);
    let _ = client.complete_composition(&as_store(&store));
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let _ = wire.take();
    gate.set_open(true);
    let _ = store.run_deferred_grants();
    assert_eq!(store.text(), "ni");
    assert!(store.composition().is_some());
    assert!(!wire.take().contains(&Sent::Enable), "no reset");
}

/// When a compositor hands on the text of an input method that is reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hands {
    /// With its answer, one to all the commits sent by then, as Mutter does.
    WithTheAnswer,
    /// On its own after the answers, one to each commit, as KWin does.
    AfterTheAnswers,
}

/// A compositor in the ways Mutter and KWin share, with an input method behind it. It
/// answers a commit with a `done` that repeats the preedit, an `enable` of an enabled
/// text input included, and only a `disable` clears the preedit, or on Mutter a leave.
struct Compositor {
    wire: Wire,
    hands: Hands,
    /// The input method commits its preedit as it is cleared, as a Korean one does.
    commits_when_cleared: bool,
    enabled: Cell<bool>,
    preedit: RefCell<Option<String>>,
    /// The text the input method committed.
    commit: RefCell<Option<String>>,
    /// The answers owed: the preedit at a commit, and the commit's number.
    answers: RefCell<Vec<(Option<String>, u32)>>,
}

impl TextInputWire for Compositor {
    fn enable(&self) {
        self.enabled.set(true);
    }

    fn enable_resets(&self) -> bool {
        false
    }

    fn disable(&self) {
        self.enabled.set(false);
    }

    fn set_surrounding_text(&self, _text: &str, _cursor: usize, _anchor: usize) {}

    fn set_text_change_cause(&self, _cause: ChangeCause) {}

    fn set_content_type(&self, _content: ContentType) {}

    fn set_cursor_rectangle(&self, _rect: Bounds<f64>) {}

    fn commit(&self) {
        self.wire.commit();
        if !self.enabled.get()
            && let Some(cleared) = self.preedit.take()
            && self.commits_when_cleared
        {
            self.commit.replace(Some(cleared));
        }
        self.owes_answer();
    }

    fn commits(&self) -> u32 {
        self.wire.commits()
    }

    fn last_word(&self) -> &RefCell<LastWord> {
        self.wire.last_word()
    }
}

impl Compositor {
    fn new(hands: Hands, commits_when_cleared: bool) -> Rc<Self> {
        Rc::new(Self {
            wire: Wire::default(),
            hands,
            commits_when_cleared,
            enabled: Cell::new(false),
            preedit: RefCell::new(None),
            commit: RefCell::new(None),
            answers: RefCell::new(Vec::new()),
        })
    }

    fn owes_answer(&self) {
        let preedit = self.preedit.borrow().clone();
        let mut answers = self.answers.borrow_mut();
        if self.hands == Hands::WithTheAnswer {
            answers.clear();
        }
        answers.push((preedit, self.commits()));
    }

    /// Answer `client` until it has nothing more to say.
    fn answers(&self, client: &TextInputClient) {
        let mut exchanged = 0;
        loop {
            let answers = self.answers.take();
            let mut commit = self.commit.take();
            if answers.is_empty() && commit.is_none() {
                break;
            }
            for (preedit, serial) in answers {
                if self.hands == Hands::WithTheAnswer {
                    client.commit_string(self, commit.take());
                }
                client.preedit(self, preedit, 0, 0);
                client.done(self, serial);
            }
            if commit.is_some() {
                client.commit_string(self, commit);
                client.done(self, self.commits());
            }
            exchanged += 1;
            assert!(exchanged < 5, "the exchange has no end");
        }
    }

    /// The text input leaves the window of `client`. KWin keeps the preedit. Mutter
    /// resets the input method once the window is out of its hearing.
    fn leaves(&self, client: &TextInputClient) {
        if self.hands == Hands::WithTheAnswer {
            self.preedit.take();
        }
        assert!(client.left(self));
    }

    /// The input method composes `word`.
    fn composes(&self, client: &TextInputClient, word: &str) {
        self.preedit.replace(Some(word.to_owned()));
        self.owes_answer();
        self.answers(client);
    }

    /// The input method closes what it composes with `text`.
    fn commits_text(&self, client: &TextInputClient, text: &str) {
        self.preedit.take();
        self.commit.replace(Some(text.to_owned()));
        self.owes_answer();
        self.answers(client);
    }
}

/// How a field ends the word the input method composes in it.
#[derive(Clone, Copy, Debug)]
enum Ends {
    Completed,
    /// The application clears the field, as on send.
    Cleared,
    /// Another field takes the focus.
    Blurred,
}

/// A compositor that repeats the preedit after an `enable`, and commits what it clears,
/// neither brings a word back that its field ended nor writes it twice, in that field or
/// in the next. The exchange of commits and answers comes to an end each time.
#[test]
fn a_word_a_field_ended_does_not_come_back_from_the_compositor() {
    let methods = [
        (Hands::WithTheAnswer, false),
        (Hands::WithTheAnswer, true),
        (Hands::AfterTheAnswers, false),
        (Hands::AfterTheAnswers, true),
    ];
    for (hands, commits_when_cleared) in methods {
        for ends in [Ends::Completed, Ends::Cleared, Ends::Blurred] {
            let named = format!("{ends:?}, {hands:?}, commits: {commits_when_cleared}");
            let store = InMemoryTextStore::new("");
            let next = InMemoryTextStore::new("");
            let client = TextInputClient::new();
            let compositor = Compositor::new(hands, commits_when_cleared);
            client.focus_store(Some(as_store(&store)));
            client.entered(Rc::clone(&compositor) as Rc<dyn TextInputWire>);
            compositor.answers(&client);
            compositor.composes(&client, "한");
            assert_eq!(store.text(), "한", "{named}");

            let (kept, active) = match ends {
                Ends::Completed => {
                    let _ = client.complete_composition(&as_store(&store));
                    ("한", &store)
                }
                Ends::Cleared => {
                    store.app_replace(span(0, 1), "");
                    ("", &store)
                }
                Ends::Blurred => {
                    client.focus_store(Some(as_store(&next)));
                    ("한", &next)
                }
            };
            compositor.answers(&client);
            assert_eq!(store.text(), kept, "{named}");
            assert_eq!(store.composition(), None, "{named}");
            let before = active.text();
            assert_eq!(next.text(), "", "{named}");

            // The same word again is a word of its own.
            compositor.composes(&client, "한");
            assert_eq!(active.text(), format!("{before}한"), "{named}");
            assert!(active.composition().is_some(), "{named}");
            compositor.commits_text(&client, "한");
            assert_eq!(active.text(), format!("{before}한"), "{named}");
            assert_eq!(active.composition(), None, "{named}");
        }
    }
}

/// A window that lost the text input as a word was composed, and has it again, starts
/// afresh: the preedit the compositor kept is no composition of the field. Where the
/// input method commits what it is made to forget, the field, which the word left with
/// the text input, has it back.
/// Red-check: enable a wire that entered without a `disable`, and the compositor
/// repeats the preedit.
/// ```diff
/// src/text/linux/text_input.rs
/// -        if !wire.enable_resets() {
/// +        if false {
/// ```
#[test]
fn a_preedit_kept_past_a_leave_composes_nothing() {
    for hands in [Hands::WithTheAnswer, Hands::AfterTheAnswers] {
        for commits_when_cleared in [false, true] {
            let text = match hands {
                Hands::AfterTheAnswers if commits_when_cleared => "한",
                _ => "",
            };
            let store = InMemoryTextStore::new("");
            let client = TextInputClient::new();
            let compositor = Compositor::new(hands, commits_when_cleared);
            client.focus_store(Some(as_store(&store)));
            client.entered(Rc::clone(&compositor) as Rc<dyn TextInputWire>);
            compositor.composes(&client, "한");
            compositor.leaves(&client);
            assert_eq!(store.text(), "", "{hands:?}: the preedit left with it");
            client.entered(Rc::clone(&compositor) as Rc<dyn TextInputWire>);
            compositor.answers(&client);
            assert_eq!(store.text(), text, "{hands:?}");
            assert_eq!(store.composition(), None, "{hands:?}");
        }
    }
}

/// A status the next field takes is told at once, though the input method did not answer
/// yet: the word composed in the field before holds nothing of this one back.
/// Red-check: keep that word as the focus moves, and a field turned protected keeps the
/// hints of ordinary text until the input method answers.
/// ```diff
/// src/text/linux/text_input.rs
///          // losing focus: it never reaches the next one.
/// -        self.input_method_leaves();
/// +        *self.pending.borrow_mut() = Pending::default();
/// ```
#[test]
fn a_word_of_the_field_before_holds_no_status_of_the_next_back() {
    let (before, next) = (InMemoryTextStore::new(""), InMemoryTextStore::new(""));
    let (client, wire) = serving(&before);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    client.focus_store(Some(as_store(&next)));
    let _ = wire.take();
    next.set_protected(true);
    assert!(wire.take().contains(&Sent::Enable));
}

/// A word that left its field with the text input is not written into another: one that
/// took the focus meanwhile, or the field of the window the text input went to.
/// Red-check: forget the word as the text input enters a window, and the text the input
/// method commits then lands there.
/// ```diff
/// src/text/linux/text_input.rs
/// -        (wire.last_word().borrow_mut()).is_entered(field.as_ref());
/// +        *wire.last_word().borrow_mut() = LastWord::None;
/// ```
#[test]
fn a_word_left_in_one_field_never_reaches_another() {
    for same_window in [false, true] {
        let (store, next) = (InMemoryTextStore::new(""), InMemoryTextStore::new(""));
        let client = TextInputClient::new();
        let other = TextInputClient::new();
        let compositor = Compositor::new(Hands::AfterTheAnswers, true);
        client.focus_store(Some(as_store(&store)));
        client.entered(Rc::clone(&compositor) as Rc<dyn TextInputWire>);
        compositor.composes(&client, "한");
        compositor.leaves(&client);
        let entered = if same_window { &client } else { &other };
        entered.focus_store(Some(as_store(&next)));
        entered.entered(Rc::clone(&compositor) as Rc<dyn TextInputWire>);
        compositor.answers(entered);
        assert_eq!(next.text(), "", "same window: {same_window}");
        compositor.composes(entered, "한");
        compositor.commits_text(entered, "한");
        assert_eq!(next.text(), "한", "a word of its own");
        assert_eq!(store.text(), "");
    }
}

/// The text of an ended word is known as its second writing by the word it told last,
/// also where answers with nothing come before it, for a second after the first answer
/// to the reset, however long the window's thread took to hear that.
/// Red-check: forget the word at an answer with nothing, and KWin's order writes it
/// twice; count the second from the reset, and a slow turn of the application does.
/// ```diff
/// src/text/linux/text_input/composed.rs
/// -            if pending.commit.is_some() || matches!(self, Self::Composed(_)) {
/// +            if true {
/// ```
/// ```diff
/// src/text/linux/text_input/composed.rs
///              text,
/// -            answered: None,
/// +            answered: Some(Instant::now()),
/// ```
#[test]
fn an_ended_words_text_is_known_for_a_second_after_the_answer() {
    let reset = Instant::now();
    let later = |ms| reset + Duration::from_millis(ms);
    let done = |preedit: &str, commit: &str| Pending {
        preedit: Some(Preedit::new(preedit.to_owned(), 0, 0)),
        commit: (!commit.is_empty()).then(|| commit.to_owned()),
        delete: None,
    };
    let ended = || {
        let mut word = LastWord::default();
        assert!(!word.hears(&done("ㅎ", ""), SentAs::Current, reset));
        assert!(!word.hears(&done("하", ""), SentAs::Current, reset));
        word.is_reset();
        word
    };
    type Heard<'a> = &'a [(&'a str, &'a str, SentAs, u64, bool)];
    let rows: [(&str, Heard<'_>); 10] = [
        ("it", &[("", "하", SentAs::Current, 0, true)]),
        (
            "past an empty answer, once",
            &[
                ("", "", SentAs::BeforeReset, 1, false),
                ("", "", SentAs::Current, 2, false),
                ("", "하", SentAs::Current, 1002, true),
                ("", "하", SentAs::Current, 1002, false),
            ],
        ),
        (
            "past a slow turn",
            &[("", "하", SentAs::Current, 5000, true)],
        ),
        (
            "late",
            &[
                ("", "", SentAs::Current, 2, false),
                ("", "하", SentAs::Current, 1003, false),
            ],
        ),
        ("another text", &[("", "하다", SentAs::Current, 0, false)]),
        (
            "the word it grew to",
            &[
                ("한", "", SentAs::BeforeReset, 0, false),
                ("", "한", SentAs::Current, 0, true),
            ],
        ),
        (
            "a letter after it",
            &[
                ("ㄱ", "하", SentAs::BeforeReset, 0, false),
                ("", "ㄱ", SentAs::Current, 0, false),
            ],
        ),
        (
            "what it composed for the field before",
            &[
                ("ㄱ", "하", SentAs::OfFieldBefore, 0, false),
                ("", "ㄱ", SentAs::Current, 0, true),
            ],
        ),
        (
            "a word of its own",
            &[
                ("하", "", SentAs::Current, 0, false),
                ("", "하", SentAs::Current, 0, false),
            ],
        ),
        (
            "past a word let go of",
            &[
                ("ㄱ", "", SentAs::Current, 0, false),
                ("", "", SentAs::Current, 0, false),
                ("", "ㄱ", SentAs::Current, 0, false),
            ],
        ),
    ];
    for (named, heard) in rows {
        let mut word = ended();
        for (step, (preedit, commit, sent, at, again)) in heard.iter().enumerate() {
            let known = word.hears(&done(preedit, commit), *sent, later(*at));
            assert_eq!(known, *again, "{named}, step {step}");
        }
    }
}

/// A letter typed right after a word that the field ended, before the input method heard
/// of that, is a word of its own: an input method that commits it as it is reset writes
/// it, once.
/// Red-check: drop the commit that repeats the last preedit, and the letter is lost.
/// ```diff
/// src/text/linux/text_input/composed.rs
/// -            SentAs::BeforeReset => Self::None,
/// +            SentAs::BeforeReset => Self::ended(text),
/// ```
#[test]
fn a_letter_typed_past_an_ended_word_is_kept_through_the_reset() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("한".into()), 3, 3);
    client.done(&*wire, wire.commits());
    let seen = wire.commits();
    let _ = client.complete_composition(&as_store(&store));
    client.commit_string(&*wire, Some("한".into()));
    client.preedit(&*wire, Some("ㄱ".into()), 3, 3);
    client.done(&*wire, seen);
    assert_eq!(store.text(), "한", "it was reset since");
    client.commit_string(&*wire, Some("ㄱ".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "한ㄱ");
}

/// The word an input method commits as its field loses the focus is the one it composed
/// by then, which the client may have heard of only after the focus moved.
#[test]
fn a_word_still_growing_as_focus_moved_never_reaches_the_next_field() {
    let first = InMemoryTextStore::new("");
    let next = InMemoryTextStore::new("");
    let (client, wire) = serving(&first);
    client.preedit(&*wire, Some("하".into()), 3, 3);
    client.done(&*wire, wire.commits());
    let seen = wire.commits();
    client.focus_store(Some(as_store(&next)));
    client.preedit(&*wire, Some("한".into()), 3, 3);
    client.done(&*wire, seen);
    for text in ["", "한"] {
        client.commit_string(&*wire, Some("한".into()));
        client.done(&*wire, wire.commits());
        assert_eq!(next.text(), text);
    }
    assert_eq!(first.text(), "하");
}

/// A `done` that left the field as the input method was told it is answered with
/// nothing, and one that changed it with the state.
#[test]
fn a_done_that_changes_nothing_is_not_answered() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    let _ = wire.take();
    client.done(&*wire, wire.commits());
    assert_eq!(wire.take(), []);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let _ = wire.take();
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    assert_eq!(wire.take(), [], "the preedit it has");
    client.commit_string(&*wire, Some("你".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(wire.surroundings(), [around("你", 3, 3)]);
}

/// A field whose status changed as it composed is enabled afresh for it once the word
/// ends. Where the application's status query panics then, the field's next change
/// does it.
#[test]
fn a_status_a_query_panics_in_is_told_later() {
    let client = TextInputClient::new();
    let wire = Rc::new(Wire::default());
    let field = Rc::new(MovesFocusOnStatus {
        inner: InMemoryTextStore::new(""),
        on_status: RefCell::new(None),
    });
    client.focus_store(Some(Rc::clone(&field) as Rc<dyn TextStore>));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    let url = TextInputOptions::new(TextInputPurpose::Url);
    field.inner.set_text_input(url);
    let _ = wire.take();

    *field.on_status.borrow_mut() = Some(Box::new(|| panic!("the status query fails")));
    client.commit_string(&*wire, Some("に".into()));
    let done = catch_unwind(AssertUnwindSafe(|| client.done(&*wire, wire.commits())));
    assert!(done.is_err(), "the panic reaches the caller");
    assert!(!wire.take().contains(&Sent::Enable));
    field.inner.app_select(caret(0));
    let sent = wire.take();
    let told = Sent::Content(ContentType::of_store(&*as_store(&field.inner)));
    assert!(sent.contains(&Sent::Enable), "{sent:?}");
    assert!(sent.contains(&told), "{sent:?}");
}

/// A field whose status query panics as the input method is reset owes it the reset
/// still, and the next change of the field sends it.
#[test]
fn a_reset_a_status_query_panics_in_is_sent_later() {
    let client = TextInputClient::new();
    let wire = Rc::new(Wire::default());
    let field = Rc::new(MovesFocusOnStatus {
        inner: InMemoryTextStore::new(""),
        on_status: RefCell::new(None),
    });
    let served = Rc::clone(&field) as Rc<dyn TextStore>;
    client.focus_store(Some(Rc::clone(&served)));
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    let _ = wire.take();

    *field.on_status.borrow_mut() = Some(Box::new(|| panic!("the status query fails")));
    let end = catch_unwind(AssertUnwindSafe(|| client.complete_composition(&served)));
    assert!(end.is_err(), "the panic reaches the caller");
    assert_eq!(wire.take(), []);
    field.inner.app_select(caret(0));
    assert_eq!(wire.take().first(), Some(&Sent::Enable));
    assert_eq!(field.inner.text(), "に");
}

#[test]
fn an_edit_held_by_the_frame_is_applied_in_order() {
    let store = InMemoryTextStore::new("");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    let (client, wire) = serving(&store);

    gate.set_open(false);
    client.commit_string(&*wire, Some("a".into()));
    client.done(&*wire, wire.commits());
    client.commit_string(&*wire, Some("b".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "", "the frame transaction holds the edits");

    gate.set_open(true);
    let _ = store.run_deferred_grants();
    assert_eq!(store.text(), "ab", "neither commit is lost, nor reordered");
    assert_eq!(
        wire.surroundings().last(),
        Some(&around("ab", 2, 2)),
        "the input method holds the last edit's state"
    );
}

#[test]
fn a_retired_client_sends_nothing_more() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    let _ = wire.take();
    client.retire();
    assert_eq!(wire.take(), [Sent::Disable, Sent::Commit]);
    client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    client.focus_store(Some(as_store(&store)));
    assert_eq!(wire.take(), []);
}

/// The field commits what it composes as the window goes, and a listener of it
/// that panics leaves the seat's text input let go of all the same.
#[test]
fn a_retirement_a_listener_panics_in_lets_go_of_the_wire() {
    let (field, _, client, wire) = balking();
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());
    field.next.set(Some(Balk::Panics));
    let raised = catch_unwind(AssertUnwindSafe(|| client.retire()));
    assert!(raised.is_err(), "the caller hears of it");
    assert_eq!(Rc::strong_count(&wire), 1);
}

/// A window that closes lets its field go, whose listener may ask for the window's
/// text input: there is none any more.
#[cfg(x11_host)]
#[test]
fn a_field_let_go_by_a_closing_window_may_ask_for_its_text_input() {
    use crate::host::Text as _;
    use crate::owner::linux::x11::WindowRef;
    use crate::text::WindowTextInput;
    use crate::text::linux::x11::X11Text;

    let text = X11Text::for_window(&WindowRef {
        xid: 1,
        id: flui_platform::WindowId::try_from_raw(1).expect("a nonzero window id"),
    });
    let (field, served, client, _wire) = balking();
    client.focus_store(None);
    let Some(WindowTextInput::Store(host)) = text.window_text_input() else {
        panic!("an open window has a text input");
    };
    host.focus_store(Some(served));
    let asked = Rc::new(Cell::new(None));
    *field.calls.borrow_mut() = Some(Box::new({
        let (text, asked) = (Rc::clone(&text), Rc::clone(&asked));
        move || asked.set(Some(text.window_text_input().is_some()))
    }));
    text.detach();
    assert_eq!(asked.get(), Some(false));
}

#[test]
fn a_deletion_counts_from_the_caret_a_too_long_selection_is_told_as() {
    let text = format!("x{}", "a".repeat(4000));
    let store = InMemoryTextStore::new(text);
    store.app_select(Selection {
        anchor: Utf16Offset::new(1),
        active: Utf16Offset::new(4001),
    });
    let (client, wire) = serving(&store);
    let [told] = wire.surroundings().try_into().expect("one state");
    assert_eq!(told.cursor, told.anchor, "a caret at the active end");

    client.delete_surrounding(&*wire, 1, 0);
    client.done(&*wire, wire.commits());
    assert_eq!(
        store.text(),
        format!("x{}", "a".repeat(3999)),
        "the byte before the caret the input method saw goes"
    );
}

#[test]
fn a_nul_reaches_the_input_method_as_one_byte_of_space() {
    let store = InMemoryTextStore::new("a\0b");
    let (_client, wire) = serving(&store);
    assert_eq!(wire.surroundings(), [around("a b", 3, 3)]);
}

#[test]
fn a_completion_held_past_a_focus_change_leaves_the_next_field_alone() {
    let first = InMemoryTextStore::new("");
    let second = InMemoryTextStore::new("next");
    let gate = CommitGate::new();
    first.set_commit_gate(gate.clone());
    let (client, wire) = serving(&first);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());

    gate.set_open(false);
    let _ = client.complete_composition(&as_store(&first));
    client.focus_store(Some(as_store(&second)));
    let _ = wire.take();

    gate.set_open(true);
    let _ = first.run_deferred_grants();
    assert_eq!(first.text(), "に");
    assert_eq!(
        wire.take(),
        [],
        "the first field's late grant neither resets nor describes the second"
    );
}

#[test]
fn a_second_seat_leaving_keeps_the_seat_the_window_serves() {
    let store = InMemoryTextStore::new("");
    let (client, first) = serving(&store);
    let second = Rc::new(Wire::default());
    let _ = first.take();
    client.entered(Rc::clone(&second) as Rc<dyn TextInputWire>);
    assert_eq!(
        first.take(),
        [Sent::Disable, Sent::Commit],
        "the seat no longer served lets the field go"
    );

    assert!(!client.left(&*first), "the first seat is no longer served");
    client.commit_string(&*first, Some("x".into()));
    client.done(&*first, first.commits());
    assert_eq!(store.text(), "", "a seat not served edits nothing");

    client.commit_string(&*second, Some("y".into()));
    client.done(&*second, second.commits());
    assert_eq!(store.text(), "y", "the served seat still edits");
}

#[test]
fn a_focus_moved_by_the_losing_fields_listener_is_the_one_kept() {
    let first = InMemoryTextStore::new("");
    let second = InMemoryTextStore::new("");
    let third = InMemoryTextStore::new("third");
    let (client, wire) = serving(&first);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());

    // Committing the composition where it was tells the field's owner, whose
    // code moves focus on.
    let host = Rc::downgrade(&client);
    let next = as_store(&third);
    first.set_owner_listener(Some(Rc::new(move || {
        if let Some(host) = host.upgrade() {
            host.focus_store(Some(Rc::clone(&next)));
        }
    })));
    client.focus_store(Some(as_store(&second)));

    let _ = wire.take();
    client.commit_string(&*wire, Some("!".into()));
    client.done(&*wire, wire.commits());
    assert_eq!(third.text(), "third!", "the newer focus request holds");
    assert_eq!(second.text(), "");
}

#[test]
fn a_field_its_frame_holds_is_described_once_it_may_be_read() {
    let store = InMemoryTextStore::new("held");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    gate.set_open(false);
    let (_client, wire) = serving(&store);
    assert_eq!(wire.surroundings(), [], "the frame holds the store");

    gate.set_open(true);
    let _ = store.run_deferred_grants();
    assert_eq!(wire.surroundings(), [around("held", 4, 4)]);
}

#[test]
fn a_completion_the_frame_held_sends_the_status_it_runs_under() {
    let store = InMemoryTextStore::new("");
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.done(&*wire, wire.commits());

    gate.set_open(false);
    let _ = client.complete_composition(&as_store(&store));
    store.set_protected(true);
    let _ = wire.take();
    gate.set_open(true);
    let _ = store.run_deferred_grants();
    let last = wire.take().into_iter().rev().find_map(|sent| match sent {
        Sent::Content(content) => Some(content),
        _ => None,
    });
    assert_eq!(
        last,
        Some(ContentType::of_store(&*as_store(&store))),
        "the password hints are the last the input method hears"
    );
    assert_eq!(
        last.map(|content| content.purpose),
        Some(ContentType::PASSWORD)
    );
}

#[test]
fn a_deletion_around_a_backward_selection_keeps_its_direction() {
    let store = InMemoryTextStore::new("xabcy");
    store.app_select(Selection {
        anchor: Utf16Offset::new(4),
        active: Utf16Offset::new(1),
    });
    let (client, wire) = serving(&store);
    client.delete_surrounding(&*wire, 1, 1);
    client.done(&*wire, wire.commits());
    assert_eq!(store.text(), "abc");
    assert_eq!(
        store.selection(),
        Selection {
            anchor: Utf16Offset::new(3),
            active: Utf16Offset::new(0),
        }
    );
}

#[test]
fn a_field_turned_protected_is_enabled_afresh_with_password_hints() {
    let store = InMemoryTextStore::new("abc");
    let (_client, wire) = serving(&store);
    let _ = wire.take();

    // A status change that keeps the content type sends nothing.
    store.set_text_input(TextInputOptions::new(TextInputPurpose::Search));
    assert_eq!(wire.take(), []);

    store.set_protected(true);
    let sent = wire.take();
    assert_eq!(
        sent.first(),
        Some(&Sent::Enable),
        "a fresh enablement: {sent:?}"
    );
    assert!(sent.contains(&Sent::Content(ContentType {
        hint: ContentType::HINT_HIDDEN_TEXT | ContentType::HINT_SENSITIVE_DATA,
        purpose: ContentType::PASSWORD,
    })));
    assert!(
        !sent.iter().any(|sent| matches!(sent, Sent::Surrounding(_))),
        "{sent:?}"
    );
    assert_eq!(sent.last(), Some(&Sent::Commit));
}

#[test]
fn a_status_change_during_composition_waits_for_preedit_to_end() {
    let store = InMemoryTextStore::new("ab");
    let (client, wire) = serving(&store);
    let _ = wire.take();

    // Start an active preedit composition.
    client.preedit(&*wire, Some("かな".to_owned()), 0, 6);
    client.done(&*wire, wire.commits());
    let _ = wire.take();
    assert!(store.composition().is_some(), "preedit is active");

    // Changing status while composing must NOT restart the IME or drop preedit.
    store.set_protected(true);
    assert_eq!(
        wire.take(),
        [],
        "no fresh enablement while composition is active"
    );
    assert!(store.composition().is_some(), "preedit is preserved");

    // Ending the composition via commit triggers the deferred fresh enablement.
    client.commit_string(&*wire, Some("かな".to_owned()));
    client.done(&*wire, wire.commits());
    let sent = wire.take();
    assert!(
        sent.contains(&Sent::Enable),
        "deferred enablement fires once composition ends: {sent:?}"
    );
    assert!(sent.contains(&Sent::Content(ContentType {
        hint: ContentType::HINT_HIDDEN_TEXT | ContentType::HINT_SENSITIVE_DATA,
        purpose: ContentType::PASSWORD,
    })));
    assert_eq!(store.composition(), None);
    assert_eq!(store.text(), "abかな");
}

#[test]
fn a_deletion_count_past_what_the_input_method_saw_stops_at_it() {
    let store = InMemoryTextStore::new("x".repeat(5000));
    let (client, wire) = serving(&store);
    client.delete_surrounding(&*wire, u32::MAX, 0);
    client.done(&*wire, wire.commits());
    assert_eq!(store.text().len(), 5000 - MAX_SURROUNDING_BYTES);
}

/// A field whose `status` moves focus once, as application code may.
struct MovesFocusOnStatus {
    inner: Rc<InMemoryTextStore>,
    on_status: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl TextStore for MovesFocusOnStatus {
    fn press_target_at(
        &self,
        point: flui_foundation::geometry::Point<f64>,
    ) -> Result<flui_platform::text::store::PressTarget, flui_platform::text::store::TextStoreError>
    {
        self.inner.press_target_at(point)
    }
    fn status(&self) -> flui_platform::text::store::TextStoreStatus {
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

    fn set_observer(
        &self,
        observer: Option<Rc<dyn flui_platform::text::store::TextStoreObserver>>,
    ) {
        self.inner.set_observer(observer);
    }
}

#[test]
fn a_focus_moved_by_a_status_query_is_the_one_served() {
    // When the status query moves focus: as the seat enters the window, or as
    // the focused field's status changes.
    for on_change in [false, true] {
        let password = InMemoryTextStore::new("");
        password.set_protected(true);
        let client = TextInputClient::new();
        let wire = Rc::new(Wire::default());
        let plain = Rc::new(MovesFocusOnStatus {
            inner: InMemoryTextStore::new("seen"),
            on_status: RefCell::new(None),
        });
        let mut moves_focus: Option<Box<dyn FnOnce()>> = Some(Box::new({
            let client = Rc::clone(&client);
            let password = as_store(&password);
            move || client.focus_store(Some(password))
        }));
        if !on_change {
            *plain.on_status.borrow_mut() = moves_focus.take();
        }
        client.focus_store(Some(Rc::clone(&plain) as Rc<dyn TextStore>));
        client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
        if on_change {
            let _ = wire.take();
            *plain.on_status.borrow_mut() = moves_focus.take();
            plain
                .inner
                .set_text_input(TextInputOptions::new(TextInputPurpose::Email));
        }

        let sent = wire.take();
        let last = sent.iter().rev().find_map(|sent| match sent {
            Sent::Content(content) => Some(*content),
            _ => None,
        });
        assert_eq!(
            last.map(|content| content.purpose),
            Some(ContentType::PASSWORD),
            "on_change={on_change}: the protected field is the last described: {sent:?}"
        );
        let after_last_enable = sent
            .iter()
            .rposition(|sent| *sent == Sent::Enable)
            .map_or(&sent[..], |at| &sent[at..]);
        assert!(
            !after_last_enable
                .iter()
                .any(|sent| matches!(sent, Sent::Surrounding(_))),
            "on_change={on_change}: no text follows the protected field's enable: {sent:?}"
        );
    }
}

#[test]
fn a_batch_sent_before_focus_moved_never_reaches_the_next_field() {
    let first = InMemoryTextStore::new("");
    let next = InMemoryTextStore::new("");
    let (client, wire) = serving(&first);
    client.preedit(&*wire, Some("に".into()), 3, 3);
    client.commit_string(&*wire, Some("typed".into()));
    client.focus_store(Some(as_store(&next)));
    client.done(&*wire, wire.commits());
    assert_eq!(next.text(), "", "the batch was the first field's");
    assert_eq!(next.composition(), None);
}

/// The compositor's answer to one field is on its way as focus moves: it
/// counts the commits it saw, fewer than the next field's first one. The
/// count wraps, and an answer on the other side of the wrap is as late.
#[test]
fn a_batch_on_its_way_as_focus_moved_never_reaches_the_next_field() {
    for commits_before in [0, u32::MAX - 2] {
        let first = InMemoryTextStore::new("");
        let next = InMemoryTextStore::new("");
        let wire = Rc::new(Wire::default());
        wire.commits.set(commits_before);
        let client = TextInputClient::new();
        client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
        client.focus_store(Some(as_store(&first)));
        let seen = wire.commits();
        client.focus_store(Some(as_store(&next)));

        client.commit_string(&*wire, Some("typed".into()));
        client.done(&*wire, seen);
        assert_eq!(next.text(), "", "the string was the first field's");

        client.commit_string(&*wire, Some("mine".into()));
        client.done(&*wire, wire.commits());
        assert_eq!(next.text(), "mine", "the next field takes its own");
    }
}

/// A field whose status changes is enabled afresh, and a string committed
/// before the input method saw it is still that field's.
#[test]
fn a_string_on_its_way_as_the_status_changed_is_kept() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    let seen = wire.commits();
    store.set_text_input(TextInputOptions::new(TextInputPurpose::Url));
    assert!(wire.commits() > seen, "the field was enabled afresh");
    client.commit_string(&*wire, Some("typed".into()));
    client.done(&*wire, seen);
    assert_eq!(store.text(), "typed");
}

/// The preedit a completion ended stays as the field's text: what the input
/// method had sent toward it, answered before it saw the reset, never adds
/// to it.
#[test]
fn a_string_on_its_way_toward_an_ended_preedit_is_dropped() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("ni".into()), 2, 2);
    client.done(&*wire, wire.commits());
    let seen = wire.commits();
    assert_eq!(
        client.complete_composition(&as_store(&store)),
        Ok(CompositionEnd::Committed)
    );
    client.commit_string(&*wire, Some("你".into()));
    client.done(&*wire, seen);
    assert_eq!(store.text(), "ni");
}
#[test]
fn a_completion_resets_what_the_input_method_sent_toward_it() {
    let store = InMemoryTextStore::new("");
    let (client, wire) = serving(&store);
    client.preedit(&*wire, Some("k".into()), 1, 1);
    client.done(&*wire, wire.commits());
    client.preedit(&*wire, Some("ka".into()), 2, 2);
    let serial = wire.commits();
    assert_eq!(
        client.complete_composition(&as_store(&store)),
        Ok(CompositionEnd::Committed)
    );
    client.done(&*wire, serial);
    assert_eq!(store.text(), "k", "the ended preedit is not composed again");
    assert_eq!(store.composition(), None);
}

#[test]
fn a_focus_a_panicking_status_query_accepted_never_overtakes_a_newer_one() {
    let queued = InMemoryTextStore::new("");
    let newer = InMemoryTextStore::new("");
    let client = TextInputClient::new();
    let wire = Rc::new(Wire::default());
    let field = Rc::new(MovesFocusOnStatus {
        inner: InMemoryTextStore::new(""),
        on_status: RefCell::new(Some(Box::new({
            let client = Rc::clone(&client);
            let queued = as_store(&queued);
            move || {
                client.focus_store(Some(queued));
                panic!("the field's status query fails");
            }
        }))),
    });
    client.focus_store(Some(Rc::clone(&field) as Rc<dyn TextStore>));
    let entered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.entered(Rc::clone(&wire) as Rc<dyn TextInputWire>);
    }));
    assert!(entered.is_err(), "the status query panicked");

    client.focus_store(Some(as_store(&newer)));
    let focused = MirrorHost::focused(&*client).expect("a field has focus");
    assert!(
        std::ptr::addr_eq(Rc::as_ptr(&focused), Rc::as_ptr(&newer)),
        "the newer focus request is the one kept"
    );
}
