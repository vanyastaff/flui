//! The mirror of a focused field that the Android and web hosts keep
//! (`text::ime`): the one edit between two versions of its text, a protected
//! field's text, and the scalars a character-bounds request covers.

use std::cell::RefCell;
use std::rc::Rc;

use super::{PROTECTED_UNIT, TextDiff, diff, document_text, scalar_spans};
use flui_platform::text::store::{LockGrant, LockTiming, TextStore};
use flui_testing::text_store_kit::InMemoryTextStore;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn a_textarea_change_is_one_edit() {
    let edit = |old: &str, new: &str| diff(&units(old), &units(new), None);
    let at = |start, old_end, new_end| {
        Some(TextDiff {
            start,
            old_end,
            new_end,
        })
    };
    assert_eq!(edit("hello", "hello"), None);
    assert_eq!(edit("hello", "hello world"), at(5, 5, 11), "appended");
    assert_eq!(edit("hello world", "hello"), at(5, 11, 5), "deleted");
    assert_eq!(edit("abc", "aXc"), at(1, 2, 2), "replaced");
    assert_eq!(edit("aaa", "aaaa"), at(3, 3, 4), "the prefix wins a tie");
    assert_eq!(edit("", "に"), at(0, 0, 1), "a composition's first text");
    // 😀 and 😁 share their high surrogate: the edit takes the pair.
    assert_eq!(edit("a😀b", "a😁b"), at(1, 3, 3), "a pair is never split");
    // U+1F600 and U+10600 share their low surrogate (DE00): the edit takes
    // the pair from the other side too.
    assert_eq!(
        edit("x\u{1F600}", "x\u{10600}"),
        at(1, 3, 3),
        "nor from its end"
    );
}

/// A protected field reads as bullets of the field's length, so the browser's
/// surface starts with the offsets the field has instead of empty.
/// An edit inside a run of equal units slides back along the run to end at
/// the new caret; it stops at the run's edge and never moves a surrogate.
fn an_edit_in_a_run_lands_at_the_caret() {
    let edit = |old: &str, new: &str, caret| diff(&units(old), &units(new), Some(caret));
    let at = |start, old_end, new_end| {
        Some(TextDiff {
            start,
            old_end,
            new_end,
        })
    };
    assert_eq!(
        edit("•••", "••", 0),
        at(0, 1, 0),
        "a backspace after the first"
    );
    assert_eq!(
        edit("•••", "••", 1),
        at(1, 2, 1),
        "a backspace after the second"
    );
    assert_eq!(edit("•••", "••", 2), at(2, 3, 2), "the run's end");
    assert_eq!(
        edit("aa", "aaa", 1),
        at(0, 0, 1),
        "an insertion before the caret"
    );
    assert_eq!(
        edit("ab•••", "ab••", 0),
        at(2, 3, 2),
        "not past the run's edge"
    );
    assert_eq!(
        edit("x•y", "xy", 0),
        at(1, 2, 1),
        "an edit outside any run stays"
    );
    assert_eq!(
        edit("😀😀", "😀", 0),
        at(2, 4, 2),
        "a surrogate pair is never moved"
    );
    assert_eq!(
        edit("aa", "aaa", 0),
        at(0, 0, 1),
        "a caret before the run stops at the text's start"
    );
    assert_eq!(
        edit("xaa", "xab", 2),
        at(2, 3, 3),
        "a replacement whose new unit differs stays"
    );
    assert_eq!(
        edit("xab", "xaa", 2),
        at(2, 3, 3),
        "a replacement whose old unit differs stays"
    );
}

fn a_protected_field_is_mirrored_as_bullets() {
    let store = InMemoryTextStore::new("secret");
    store.set_protected(true);
    let read: Rc<RefCell<String>> = Rc::default();
    let out = Rc::clone(&read);
    store
        .request_lock(
            LockGrant::read(move |session| *out.borrow_mut() = document_text(session)),
            LockTiming::Sync,
        )
        .map(drop)
        .expect("a free store grants a read");
    assert_eq!(*read.borrow(), PROTECTED_UNIT.to_string().repeat(6));
}

/// A character-bounds request names code units; each lands on the scalar
/// that holds it, and a surrogate pair is one scalar however it is cut.
fn character_bounds_follow_scalars() {
    let span = |start, end| (start, end);
    let spans = |text: &str, start, end| {
        scalar_spans(text, start, end)
            .into_iter()
            .map(|range| (range.start().get(), range.end().get()))
            .collect::<Vec<_>>()
    };
    // "😀か" is units [D83D, DE00, 304B].
    assert_eq!(
        spans("😀か", 0, 3),
        [span(0, 2), span(2, 3)],
        "both scalars"
    );
    assert_eq!(spans("😀か", 0, 1), [span(0, 2)], "half a pair is the pair");
    assert_eq!(
        spans("😀か", 1, 3),
        [span(0, 2), span(2, 3)],
        "from the low half"
    );
    assert_eq!(spans("😀か", 2, 3), [span(2, 3)]);
    assert_eq!(
        spans("ab", 1, 9),
        [span(1, 2)],
        "beyond the text is not listed"
    );
    assert_eq!(
        spans("ab", 1, 1),
        Vec::<(usize, usize)>::new(),
        "an empty request"
    );
}

#[test]
fn mirror_text_table() {
    crate::table_test::run_table(
        "mirror_text_table",
        &[
            (
                "a_textarea_change_is_one_edit",
                a_textarea_change_is_one_edit,
            ),
            (
                "an_edit_in_a_run_lands_at_the_caret",
                an_edit_in_a_run_lands_at_the_caret,
            ),
            (
                "a_protected_field_is_mirrored_as_bullets",
                a_protected_field_is_mirrored_as_bullets,
            ),
            (
                "character_bounds_follow_scalars",
                character_bounds_follow_scalars,
            ),
        ],
    );
}
