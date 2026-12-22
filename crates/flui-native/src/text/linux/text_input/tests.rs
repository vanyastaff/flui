//! `zwp_text_input_v3`'s rules over a field's store, on the reference store.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Bounds;
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    Capitalization, CommitGate, Composition, CompositionEnd, Correction, NumberFormat, Selection,
    TextInputOptions, TextInputPurpose, TextStore, TextStoreHost, TextStoreStatus,
};
use flui_testing::text_store_kit::InMemoryTextStore;

use super::{
    ChangeCause, ContentType, MAX_SURROUNDING_BYTES, Surrounding, TextInputClient, TextInputWire,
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
    assert!(client.focused().is_none(), "focus moved anyway");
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
    let focused = client.focused().expect("a field has focus");
    assert!(
        std::ptr::addr_eq(Rc::as_ptr(&focused), Rc::as_ptr(&newer)),
        "the newer focus request is the one kept"
    );
}
