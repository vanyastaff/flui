//! The decidable half of the web backend's text input (`text::web::ime`):
//! which virtual keyboard a field asks for, and what a field's element shows
//! of a store's text. Which keys belong to the input method is
//! `input::web::keys`'s; the mirror's own rules are `text::ime`'s; the DOM
//! side runs in Chrome (`tests/web_browser.rs`).

use std::rc::Rc;

use super::{
    FieldValue, autocapitalize, autocomplete, composition_end, correction, enter_key_hint,
    field_change, field_edit, input_mode, range, text_update,
};
use flui_platform::text::store::{
    Autofill, Capitalization, Composition, Correction, EnterAction, LockGrant, LockTiming,
    NumberFormat, Selection, TextInputOptions, TextInputPurpose, TextStore, TextStoreEdit,
    TextStoreStatus, utf16::Utf16Offset,
};
use flui_testing::text_store_kit::InMemoryTextStore;

/// The purpose a field was built with picks the virtual keyboard the browser
/// shows; free text, a signed number (iOS's pads have no minus) and a
/// purpose this backend has no keyboard for get plain text.
#[test]
fn the_purpose_picks_the_input_mode() {
    let number = |signed, decimal| TextInputPurpose::Number(NumberFormat { signed, decimal });
    let rows = [
        (TextInputPurpose::Text, "text"),
        (TextInputPurpose::Email, "email"),
        (TextInputPurpose::Url, "url"),
        (TextInputPurpose::Phone, "tel"),
        (number(false, false), "numeric"),
        (number(false, true), "decimal"),
        (number(true, false), "text"),
        (number(true, true), "text"),
        (TextInputPurpose::Search, "search"),
    ];
    for (purpose, expected) in rows {
        assert_eq!(input_mode(purpose), expected, "{purpose:?}");
    }
}

/// The hidden editor offers the browser nothing to fill, and a protected one
/// is no login field; the semantics host's field is filled as a native field
/// is: with what its autofill names, else a password when protected, else
/// what its purpose names.
#[test]
fn the_status_picks_what_the_browser_fills_in() {
    let status = |options, protected| {
        TextStoreStatus::EDITABLE_SINGLE_LINE
            .with_text_input(options)
            .with_protected(protected)
    };
    let of = TextInputOptions::new;
    let text = TextInputOptions::TEXT;
    let rows = [
        (text, false, "off", "off"),
        (of(TextInputPurpose::Email), false, "off", "email"),
        (of(TextInputPurpose::Url), false, "off", "url"),
        (of(TextInputPurpose::Phone), false, "off", "tel"),
        (
            of(TextInputPurpose::Number(NumberFormat::WHOLE)),
            false,
            "off",
            "off",
        ),
        (of(TextInputPurpose::Search), false, "off", "off"),
        (text, true, "new-password", "current-password"),
        (text.autofill(Autofill::Username), false, "off", "username"),
        (
            text.autofill(Autofill::NewPassword),
            true,
            "new-password",
            "new-password",
        ),
        (
            text.autofill(Autofill::CurrentPassword),
            true,
            "new-password",
            "current-password",
        ),
        (
            of(TextInputPurpose::Number(NumberFormat::WHOLE)).autofill(Autofill::OneTimeCode),
            false,
            "off",
            "one-time-code",
        ),
    ];
    for (options, protected, hidden, native) in rows {
        let status = status(options, protected);
        assert_eq!(autocomplete(&status, false), hidden, "{options:?} hidden");
        assert_eq!(autocomplete(&status, true), native, "{options:?} native");
    }
}

/// The Enter key says the action the field names; a query's searches (the
/// default its purpose picks), and any other field states `enter`, so the
/// browser never picks a label (and a focus move) of its own.
#[test]
fn the_status_labels_the_enter_key() {
    let single = TextStoreStatus::EDITABLE_SINGLE_LINE;
    assert_eq!(enter_key_hint(&single), "enter");
    assert_eq!(
        enter_key_hint(&single.with_text_input(TextInputOptions::new(TextInputPurpose::Search))),
        "search"
    );
    let multi = single.with_single_line(false);
    assert_eq!(enter_key_hint(&multi), "enter");
    for (action, expected) in [
        (EnterAction::Done, "done"),
        (EnterAction::Go, "go"),
        (EnterAction::Next, "next"),
        (EnterAction::Previous, "previous"),
        (EnterAction::Search, "search"),
        (EnterAction::SendMessage, "send"),
    ] {
        let options = TextInputOptions::TEXT.enter_action(action);
        assert_eq!(
            enter_key_hint(&single.with_text_input(options)),
            expected,
            "{action:?}"
        );
        assert_eq!(
            enter_key_hint(&multi.with_text_input(options)),
            expected,
            "{action:?} on many lines"
        );
    }
}

/// The capitalization and correction a field asks for are its
/// `autocapitalize`, `autocorrect` and `spellcheck`; a protected field gets
/// none of them.
#[test]
fn the_status_picks_capitalization_and_correction() {
    let status = |options, protected| {
        TextStoreStatus::EDITABLE_SINGLE_LINE
            .with_text_input(options)
            .with_protected(protected)
    };
    let text = TextInputOptions::TEXT;
    for (shift, expected) in [
        (Capitalization::None, "off"),
        (Capitalization::Sentences, "sentences"),
        (Capitalization::Words, "words"),
        (Capitalization::Characters, "characters"),
    ] {
        assert_eq!(
            autocapitalize(&status(text.capitalization(shift), false)),
            expected,
            "{shift:?}"
        );
        assert_eq!(
            autocapitalize(&status(text.capitalization(shift), true)),
            "off"
        );
    }
    for (corrects, expected) in [
        (Correction::Off, ("off", "false")),
        (Correction::Suggestions, ("off", "true")),
        (Correction::Autocorrect, ("on", "true")),
    ] {
        assert_eq!(
            correction(&status(text.correction(corrects), false)),
            expected,
            "{corrects:?}"
        );
        assert_eq!(
            correction(&status(text.correction(corrects), true)),
            ("off", "false")
        );
        let code = text.correction(corrects).autofill(Autofill::OneTimeCode);
        assert_eq!(
            correction(&status(code, false)),
            ("off", "false"),
            "a one-time code shown in clear is not corrected"
        );
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A single-line input shows the store's text without its line feeds and
/// carriage returns, a textarea with a line feed for each line break; each
/// shown offset is a store offset and back, an edit next to a dropped unit
/// keeping it.
#[test]
fn a_field_shows_the_store_s_text_as_the_browser_holds_it() {
    let store = units("a\nb\r\nc\rd");
    let line = FieldValue::of(&store, true);
    let area = FieldValue::of(&store, false);
    assert_eq!(line.shown(), units("abcd"));
    assert_eq!(area.shown(), units("a\nb\nc\nd"));

    let rows = [
        ((0, 0), (0, 0), "the caret at the start"),
        ((1, 1), (2, 2), "the caret past the dropped line feed"),
        ((0, 1), (0, 1), "the unit before a dropped one, without it"),
        ((1, 2), (2, 3), "the unit after a dropped one, without it"),
        ((0, 4), (0, 8), "everything"),
        ((2, 1), (2, 3), "ordered"),
        ((9, 9), (8, 8), "clamped to the end"),
    ];
    for ((start, end), store_range, why) in rows {
        assert_eq!(line.store_range(start, end), store_range, "{why}");
    }
    let back = [
        (0, 0),
        (1, 1),
        (2, 1),
        (3, 2),
        (5, 2),
        (6, 3),
        (7, 3),
        (8, 4),
    ];
    for (offset, shown) in back {
        assert_eq!(line.shown_offset(offset), shown, "store offset {offset}");
    }
    // A textarea shows a CRLF as one line feed.
    assert_eq!(
        area.store_range(3, 4),
        (3, 5),
        "a CRLF's line feed is the pair"
    );
    assert_eq!(area.shown_offset(4), 3);
}

/// An edit of the shown text is the edit of the store's units it covers,
/// after which the value shows the edited store as the browser would hold
/// it: deleting a textarea's line feed deletes the whole CRLF, and a line
/// feed typed after a lone carriage return makes one line break of the two.
#[test]
fn an_edit_of_the_shown_text_is_an_edit_of_the_store() {
    let rows = [
        (
            "a\nb",
            true,
            (1, 2, "x"),
            (2, 3),
            "a\nx",
            "replacing the unit after a dropped line feed",
        ),
        (
            "a\nb",
            true,
            (0, 1, ""),
            (0, 1),
            "\nb",
            "deleting the unit before it",
        ),
        (
            "a\nb",
            true,
            (1, 1, "x"),
            (2, 2),
            "a\nxb",
            "inserting at it",
        ),
        ("a\nb", true, (0, 2, ""), (0, 3), "", "deleting across it"),
        (
            "\nab",
            true,
            (0, 0, "x"),
            (1, 1),
            "\nxab",
            "inserting past a leading one",
        ),
        (
            "ab\n",
            true,
            (2, 2, "x"),
            (3, 3),
            "ab\nx",
            "inserting past a trailing one",
        ),
        (
            "a\r\nb",
            false,
            (1, 2, ""),
            (1, 3),
            "ab",
            "deleting a CRLF's line feed",
        ),
        (
            "a\r\nb",
            false,
            (2, 2, "x"),
            (3, 3),
            "a\r\nxb",
            "inserting after a CRLF",
        ),
        (
            "a\rb",
            false,
            (2, 2, "\n"),
            (2, 2),
            "a\r\nb",
            "a line feed after a lone carriage return",
        ),
    ];
    for (text, single_line, (start, old_end, inserted), replaced, edited, why) in rows {
        let mut value = FieldValue::of(&units(text), single_line);
        assert_eq!(
            value.replace(start, old_end, &units(inserted)),
            replaced,
            "{why}"
        );
        assert_eq!(value, FieldValue::of(&units(edited), single_line), "{why}");
    }
}

/// Run `edit` in `store` under a read-write lock, which a free store grants
/// at once.
fn edit(
    store: &Rc<InMemoryTextStore>,
    edit: impl FnOnce(&mut dyn TextStoreEdit) -> bool + 'static,
) {
    let _granted = store
        .request_lock(
            LockGrant::read_write(move |session| assert!(edit(session), "the store took the edit")),
            LockTiming::Sync,
        )
        .expect("a free store grants a sync lock");
}

fn composing(start: usize, end: usize) -> Composition {
    Composition {
        range: range(
            u32::try_from(start).expect("short"),
            u32::try_from(end).expect("short"),
        ),
        hides_caret: false,
    }
}

/// An `EditContext`'s `textupdate` puts the browser's text in the field and
/// composes it while the input method composes; `compositionend` ends the
/// composition and keeps its text.
#[test]
fn an_edit_context_composition_reaches_the_store() {
    let store = InMemoryTextStore::new("ab");
    edit(&store, |session| {
        text_update(session, range(2, 2), "に", range(3, 3), true)
    });
    assert_eq!(store.text(), "abに");
    assert_eq!(store.composition(), Some(composing(2, 3)));
    edit(&store, |session| {
        text_update(session, range(2, 3), "日本", range(4, 4), true)
    });
    assert_eq!(store.text(), "ab日本");
    assert_eq!(store.composition(), Some(composing(2, 4)));
    assert_eq!(store.selection(), Selection::collapsed(Utf16Offset::new(4)));
    edit(&store, composition_end);
    assert_eq!(store.text(), "ab日本", "the composed text stays");
    assert_eq!(store.composition(), None);
}

/// A textarea's change composes what it inserted while the input method
/// composes; a read with no change after the composition ends ends it.
#[test]
fn a_textarea_composition_reaches_the_store() {
    let store = InMemoryTextStore::new("ab");
    let mut mirror = FieldValue::of(&units("ab"), false);
    let change = field_change(&mut mirror, &units("abか"), None);
    assert_eq!(mirror.shown(), units("abか").as_slice());
    assert_eq!(
        field_change(&mut mirror, &units("abか"), None),
        None,
        "no change is no edit"
    );
    let caret = Selection::collapsed(Utf16Offset::new(3));
    edit(&store, move |session| {
        field_edit(session, change.as_ref(), caret, true)
    });
    assert_eq!(store.text(), "abか");
    assert_eq!(store.composition(), Some(composing(2, 3)));
    edit(&store, move |session| {
        field_edit(session, None, caret, false)
    });
    assert_eq!(store.text(), "abか");
    assert_eq!(store.composition(), None);
    assert_eq!(store.selection(), caret);
}

/// A textarea's change is only what differs, so a code unit typed into the
/// preedit or deleted from it grows or shrinks the composition it touches,
/// which keeps its start.
#[test]
fn a_textarea_change_inside_the_preedit_keeps_the_composition() {
    let store = InMemoryTextStore::new("ab");
    let mut mirror = FieldValue::of(&units("ab"), false);
    for (value, composition) in [("abに", (2, 3)), ("abにほ", (2, 4)), ("abに", (2, 3))] {
        let change = field_change(&mut mirror, &units(value), None);
        let caret = Selection::collapsed(Utf16Offset::new(composition.1));
        edit(&store, move |session| {
            field_edit(session, change.as_ref(), caret, true)
        });
        assert_eq!(store.text(), value);
        assert_eq!(
            store.composition(),
            Some(composing(composition.0, composition.1)),
            "{value}"
        );
    }
}

/// A deletion inside a run of equal units replaces the unit before the
/// element's caret, not the run's last one: in "aaa" a backspace after the
/// first `a` leaves the caret at 1 and replaces `1..2`.
#[test]
fn a_deletion_in_a_run_replaces_the_unit_at_the_caret() {
    let mut mirror = FieldValue::of(&units("aaa"), false);
    let change = field_change(&mut mirror, &units("aa"), Some(1)).expect("the value changed");
    assert_eq!(change.replaced, range(1, 2));
    assert_eq!(change.units, 0);
    let mut mirror = FieldValue::of(&units("aaa"), false);
    let change = field_change(&mut mirror, &units("aa"), None).expect("the value changed");
    assert_eq!(
        change.replaced,
        range(2, 3),
        "without a caret the edit ends the run"
    );
}
