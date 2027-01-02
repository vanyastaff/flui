//! An editing value alone: what a write does to its placeholders, what an edit asks of the
//! heap, and what a copy shares. A field's writes are `tests/editing_value.rs`.
//!
//! The tables write a value as text: a digit is the placeholder of that number, `*` a U+FFFC
//! that is a character.

use std::cell::Cell;

use flui_foundation::testing::heap::HeapCounts;
use flui_view::ViewExt as _;

use super::*;
use crate::SizedBox;

/// A content that knows its number and counts the ones still alive.
struct Chip {
    number: usize,
    alive: Rc<Cell<usize>>,
}

impl Chip {
    fn new(number: usize, alive: &Rc<Cell<usize>>) -> Self {
        alive.set(alive.get() + 1);
        Self {
            number,
            alive: Rc::clone(alive),
        }
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        self.alive.set(self.alive.get() - 1);
    }
}

impl PlaceholderContent for Chip {
    fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
        SizedBox::new(8.0, 8.0).boxed()
    }
}

/// The characters `written` stands for.
fn marked(written: &str) -> String {
    written
        .chars()
        .map(|c| {
            if c == '*' || c.is_ascii_digit() {
                MARK
            } else {
                c
            }
        })
        .collect()
}

/// The value `written` stands for.
fn value_counting(written: &str, alive: &Rc<Cell<usize>>) -> EditingText {
    let mut value = EditingText::default();
    for c in written.chars() {
        let end = value.as_str().len();
        if let Some(number) = c.to_digit(10) {
            let chip = Chip::new(number as usize, alive);
            value
                .insert_placeholder(end, chip)
                .expect("the end of the text");
        } else {
            value
                .replace(end..end, &marked(c.encode_utf8(&mut [0; 4])))
                .expect("the end of the text");
        }
    }
    value
}

fn value(written: &str) -> EditingText {
    value_counting(written, &Rc::default())
}

/// `value` as the tables write it, once its invariant is checked.
fn written(value: &EditingText) -> String {
    let mut last = None;
    for placeholder in value.placeholders() {
        let at = placeholder.offset();
        assert!(last < Some(at), "sorted, no offset twice: {value:?}");
        assert!(value.as_str()[at..].starts_with(MARK), "{value:?}");
        assert_eq!(
            value.placeholder_at(at).map(|found| found.id()),
            Some(placeholder.id())
        );
        assert_eq!(
            value
                .placeholders()
                .filter(|other| other.id() == placeholder.id())
                .count(),
            1,
            "no id twice: {value:?}"
        );
        last = Some(at);
    }
    let shown = value.as_str().char_indices().map(|(at, c)| {
        let chip = value
            .placeholder_at(at)
            .map(|placeholder| placeholder.content::<Chip>().expect("a chip").number);
        match (chip, c) {
            (Some(number), _) => char::from_digit(number as u32, 10).expect("one digit"),
            (None, MARK) => '*',
            (None, c) => c,
        }
    });
    shown.collect()
}

/// The bytes of the characters `range` of `written`.
fn bytes(written: &str, range: Range<usize>) -> Range<usize> {
    let marked = marked(written);
    let at = |index: usize| {
        marked
            .char_indices()
            .nth(index)
            .map_or(marked.len(), |(at, _)| at)
    };
    at(range.start)..at(range.end)
}

/// Before, the characters replaced, the new text, after.
type Row = (&'static str, Range<usize>, &'static str, &'static str);

/// Runs each row through both writers, checks the text by a string's own replace and that no
/// content outlives its placeholder.
fn assert_rows(rows: &[Row]) {
    for (before, range, text, after) in rows {
        let row = format!("{before:?} {range:?} {text:?}");
        let range = bytes(before, range.clone());
        let text = marked(text);
        let mut plain = marked(before);
        plain.replace_range(range.clone(), &text);

        let alive = Rc::new(Cell::new(0));
        let mut edited = value_counting(before, &alive);
        edited
            .replace(range.clone(), &text)
            .expect("on the characters");
        assert_eq!(edited.as_str(), plain, "{row}");
        assert_eq!(written(&edited), *after, "{row}");
        assert_eq!(alive.get(), edited.placeholders().len(), "{row}");

        let original = value(before);
        for shared in [false, true] {
            let mut snapshot = EditingSnapshot::from(original.clone());
            let other = shared.then(|| snapshot.clone());
            snapshot.replace(range.clone(), &text, &mut Orphans::default());
            assert_eq!(written(&snapshot), *after, "{row}, shared: {shared}");
            if let Some(other) = other {
                assert_eq!(*other, original, "{row}: the other holder keeps its value");
            }
        }
    }
}

#[test]
fn an_editing_text_keeps_its_placeholders_through_every_replace() {
    assert_rows(&[
        // Before, after and beside.
        ("ab0cd", 0..1, "", "b0cd"),
        ("ab0cd", 0..2, "xyz", "xyz0cd"),
        ("ab0cd", 3..5, "é", "ab0é"),
        ("ab0cd", 2..2, "x", "abx0cd"),
        ("ab0cd", 3..3, "x", "ab0xcd"),
        ("0", 0..0, "*", "*0"),
        ("0", 1..1, "*", "0*"),
        // Over it: as many characters, fewer, more.
        ("ab0cd", 1..4, "x*y", "ax0yd"),
        ("ab0cd", 1..4, "xy", "axyd"),
        ("ab0cd", 1..4, "x*y*", "ax*y*d"),
        ("ab0cd", 2..3, "*", "ab0cd"),
        ("ab0cd", 2..3, "", "abcd"),
        ("ab0cd", 2..3, "x", "abxcd"),
        // Several, and characters among them: the n-th is what the n-th was.
        ("0a*b1", 0..5, "x*y*z*w", "x0y*z1w"),
        ("0a*b1", 0..5, "x*y*z", "x*y*z"),
        ("0a1b2", 1..3, "", "0b2"),
        ("0a1b2", 0..5, "", ""),
        // The ones after the range move by the change in length.
        ("a0b1c", 0..1, "éé", "éé0b1c"),
        ("a0b1c", 2..3, "", "a01c"),
    ]);
}

#[test]
fn a_replace_reaches_only_the_stretch_it_changes() {
    assert_rows(&[
        // The whole value, with one word changed.
        ("to 0 and 1 now", 0..14, "to * or * now", "to 0 or 1 now"),
        // One chip's character left out.
        ("to 0 and 1 now", 0..14, "to and * now", "to and 1 now"),
        ("to 0 and 1 now", 0..14, "to * and  now", "to 0 and  now"),
        // Nothing changed.
        ("to 0 and 1 now", 0..14, "to * and * now", "to 0 and 1 now"),
        // The stretch is taken on whole characters: é and è share their first byte.
        ("é0è", 0..3, "è*é", "è0é"),
    ]);
}

/// One deletion that a text could show at more than one place takes the placeholders of every
/// place; the same deletion over the character's own range takes that one.
#[test]
fn a_write_inside_a_run_of_chips_removes_what_the_text_cannot_place() {
    assert_rows(&[
        ("01", 0..2, "*", "*"),
        ("012", 0..3, "**", "**"),
        ("a012b", 0..5, "a**b", "a**b"),
        ("0x1x", 0..4, "*x", "*x"),
        ("a0x1xb", 0..6, "a*xb", "a*xb"),
        ("a01b", 0..4, "a*b", "a*b"),
        // The first and the last place hold characters alone, the one between a placeholder.
        ("*0*", 0..3, "**", "**"),
        // Repeated text beside a chip is not a chip: it stays.
        ("0aab", 0..4, "*ab", "0ab"),
        ("aab0", 0..4, "ab*", "ab0"),
        // Each over its own range.
        ("01", 0..1, "", "1"),
        ("01", 1..2, "", "0"),
        ("012", 1..2, "", "02"),
        ("0x1x", 0..2, "", "1x"),
        ("0x1x", 2..4, "", "0x"),
        // One deletion of repeated text does not reach over its range.
        ("0123", 1..3, "*", "0*3"),
    ]);
}

#[test]
fn a_range_off_the_characters_is_refused_and_changes_nothing() {
    let mut edited = value("é0b");
    let before = edited.clone();
    let len = edited.as_str().len();
    let reversed = Range { start: 5, end: 2 };
    let ranges = [1..2, 0..1, 3..5, len..len + 1, len + 1..len + 1, reversed];
    for range in ranges {
        let error = edited.replace(range.clone(), "x").expect_err("refused");
        assert_eq!(
            error.to_string(),
            format!(
                "bytes {}..{} are not on the characters of a text of {len} bytes",
                range.start, range.end
            )
        );
        assert_eq!(
            edited.text_without_placeholders(range),
            Err(error),
            "a read is refused as a write is"
        );
    }
    let alive = Rc::new(Cell::new(0));
    for at in [1, 3, len + 1] {
        assert!(matches!(
            edited.insert_placeholder(at, Chip::new(1, &alive)),
            Err(InsertPlaceholderError::Offset(_))
        ));
    }
    assert_eq!(alive.get(), 0, "a refused content is dropped");
    assert_eq!(edited, before);
}

#[test]
fn a_mint_with_no_id_left_refuses_the_placeholder() {
    let ids = AtomicIdMint::starting_after(u64::MAX - 1);
    let alive = Rc::new(Cell::new(0));
    let last = Placeholder::mint_from(&ids, Chip::new(0, &alive));
    assert!(last.is_ok(), "one id is left");
    assert!(matches!(
        Placeholder::mint_from(&ids, Chip::new(1, &alive)),
        Err(InsertPlaceholderError::Exhausted(_))
    ));
    assert_eq!(alive.get(), 1, "the refused content is dropped");
}

#[test]
fn the_text_is_cut_at_each_placeholder() {
    for (before, segments) in [
        ("", vec![]),
        ("a*b", vec!["a*b"]),
        ("0", vec!["0"]),
        ("01a*2é", vec!["0", "1", "a*", "2", "é"]),
    ] {
        let value = value(before);
        let cut: Vec<String> = value
            .segments()
            .map(|segment| match segment {
                EditingSegment::Text(text) => text.replace(MARK, "*"),
                EditingSegment::Placeholder(placeholder) => {
                    let chip = placeholder.content::<Chip>().expect("a chip");
                    chip.number.to_string()
                }
            })
            .collect();
        assert_eq!(cut, segments, "{before:?}");
    }
}

#[test]
fn text_without_placeholders_keeps_the_characters_that_are_text() {
    for (before, range, text) in [
        ("a0b*1c", 0..6, "ab*c"),
        ("a0b*1c", 1..2, ""),
        ("a0b*1c", 2..4, "b*"),
        ("a0b*1c", 0..0, ""),
        ("01", 0..2, ""),
        ("é0é", 0..3, "éé"),
    ] {
        let value = value(before);
        let range = bytes(before, range);
        let held = value
            .text_without_placeholders(range.clone())
            .expect("on the characters");
        assert_eq!(held, marked(text), "{before:?} {range:?}");
        assert_eq!(value.holds_text(range), !text.is_empty(), "{before:?}");
    }
}

fn allocations(work: impl FnOnce()) -> u64 {
    HeapCounts::during(work).0.allocations
}

/// None where nothing else holds the value and its buffer has room; the copied text and the handle
/// to it where another holder keeps the older one.
#[test]
fn an_edit_of_a_value_without_placeholders_copies_only_a_shared_one() {
    for (range, text) in [(1..2, "x"), (1..3, ""), (3..3, "")] {
        let mut alone = EditingSnapshot::from(EditingText::from("abcdefghij"));
        let mut orphans = Orphans::default();
        assert_eq!(
            allocations(|| alone.replace(range.clone(), text, &mut orphans)),
            0,
            "nothing else holds the value: {range:?} {text:?}"
        );

        let kept = alone.as_str().to_owned();
        let mut shared = alone.clone();
        assert_eq!(
            allocations(|| shared.replace(range.clone(), text, &mut orphans)),
            2,
            "the text and the handle to it: {range:?} {text:?}"
        );
        assert_eq!(
            allocations(|| shared.replace(range.clone(), text, &mut orphans)),
            0,
            "the copy is this holder's alone: {range:?} {text:?}"
        );
        assert_eq!(alone.as_str(), kept, "the other holder keeps its value");
    }

    let mut value = EditingText::from("abcdef");
    assert_eq!(
        allocations(|| value.replace(1..2, "x").expect("in range")),
        0
    );
}

#[test]
fn an_edit_of_a_value_with_placeholders_allocates_only_for_its_text() {
    let mut orphans = Orphans::default();
    let before = "ab0cd1*2";
    let whole = marked(before);
    let edits = [
        (bytes(before, 0..1), "x".to_owned()),
        (bytes(before, 0..8), whole.clone()),
        (bytes(before, 0..8), whole.replacen('b', "x", 1)),
        (bytes(before, 1..4), marked("x*")),
    ];
    for (range, text) in edits {
        let mut alone = EditingSnapshot::from(value(before));
        let mut shared = EditingSnapshot::from(value(before));
        let _other = shared.clone();
        assert_eq!(
            allocations(|| alone.replace(range.clone(), &text, &mut orphans)),
            0,
            "nothing else holds the value: {range:?} {text:?}"
        );
        assert_eq!(
            allocations(|| shared.replace(range.clone(), &text, &mut orphans)),
            3,
            "the text, the handle to it and the list: {range:?} {text:?}"
        );
    }

    let mut value = value(before);
    value.text.reserve(MARK_LEN);
    value.placeholders.reserve(1);
    let chip = Chip::new(3, &Rc::default());
    let at = bytes(before, 1..1).start;
    assert_eq!(
        allocations(|| {
            value.insert_placeholder(at, chip).expect("in range");
        }),
        1,
        "the content"
    );
}

#[test]
fn a_cloned_value_shares_its_ids_and_contents() {
    let alive = Rc::new(Cell::new(0));
    let original = value_counting("a0b1", &alive);
    let mut copy = original.clone();
    assert_eq!(copy, original);
    assert_eq!(alive.get(), 2, "a clone copies no content");
    let content = |value: &EditingText, byte| {
        std::ptr::from_ref(
            value
                .placeholder_at(byte)
                .and_then(|placeholder| placeholder.content::<Chip>())
                .expect("a chip"),
        )
    };
    assert_eq!(content(&copy, 1), content(&original, 1));

    copy.replace(1..1 + MARK_LEN, "").expect("in range");
    assert_eq!(written(&copy), "ab1");
    assert_eq!(written(&original), "a0b1");
    drop(original);
    assert_eq!(alive.get(), 1, "the last holder of the first content went");

    let a = TextEditingController::with_value(copy);
    let b = TextEditingController::new();
    b.set_value(a.value());
    assert!(Rc::ptr_eq(&a.value().0, &b.value().0), "one value, shared");
    b.set_caret_byte_offset(0);
    b.insert_str("x");
    assert_eq!(written(&a.value()), "ab1");
    assert_eq!(written(&b.value()), "xab1");
    assert_eq!(alive.get(), 1);
}

/// The one content whose `build` is a failure: neither comparing nor printing a value asks one.
struct Untouched;

impl PlaceholderContent for Untouched {
    fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
        panic!("a comparison built a content");
    }
}

#[test]
fn two_values_are_equal_by_text_and_ids_without_calling_a_content() {
    let mut a = EditingText::from("ab");
    let id = a.insert_placeholder(1, Untouched).expect("in range");
    let b = a.clone();
    assert_eq!(a, b);
    assert_eq!(EditingSnapshot::from(a.clone()), EditingSnapshot::from(b));
    assert_eq!(
        format!("{a:?}"),
        format!(
            "EditingText {{ text: {:?}, placeholders: [{id:?}] }}",
            a.as_str()
        )
    );

    let same_text = EditingText::from(a.as_str());
    assert_ne!(a, same_text, "a character is no placeholder");
    let mut other_id = EditingText::from("ab");
    other_id.insert_placeholder(1, Untouched).expect("in range");
    assert_eq!(a.as_str(), other_id.as_str());
    assert_ne!(a, other_id, "two ids");
    assert_eq!(
        EditingSnapshot::from(a).text_alone(),
        EditingSnapshot::from(other_id).text_alone(),
        "one text"
    );
}

/// A handle removes its placeholder from the controller it was made with and from no other, once,
/// and keeps that controller alive for nobody.
#[test]
fn a_handle_acts_on_its_own_controller_and_does_not_hold_it() {
    let alive = Rc::new(Cell::new(0));
    let a = TextEditingController::with_value(value_counting("a0b", &alive));
    let b = TextEditingController::with_value(a.value());
    let id = a.value().placeholders().next().expect("a chip").id();
    let field = TakesEdits {
        enabled: Rc::new(Cell::new(true)),
        read_only: Rc::default(),
    };
    let (in_a, in_b) = (
        PlaceholderHandle::new(id, &a, &field),
        PlaceholderHandle::new(id, &b, &field),
    );
    assert_eq!(in_a.id(), id);
    assert_eq!(in_a, in_a.clone());
    assert_ne!(in_a, in_b, "one id, two controllers");
    assert_eq!(
        format!("{in_a:?}"),
        format!("PlaceholderHandle({id:?})"),
        "the id alone"
    );

    assert!(in_b.remove());
    assert_eq!((a.text(), b.text()), (marked("a0b"), "ab".to_owned()));
    assert!(!in_b.remove(), "the value no longer holds it");
    assert!(b.undo());
    assert!(in_b.remove(), "an undo brought it back under its id");

    drop((a, b));
    assert_eq!(alive.get(), 0, "neither handle kept a controller");
    assert!(!in_a.remove() && !in_b.remove());
}

#[test]
fn shared_text_caches_once_across_reads_and_invalidates_on_in_place_edit() {
    let mut orphans = Orphans::default();
    let short = EditingSnapshot::from(EditingText::from("short inline"));
    assert_eq!(
        allocations(|| {
            assert_eq!(short.shared_text().as_str(), "short inline");
        }),
        0,
        "inline SmolStr shared_text allocates nothing"
    );

    let mut snapshot = EditingSnapshot::from(EditingText::from(
        "long heap-backed shared document exceeding inline smolstr",
    ));
    let first = snapshot.shared_text();
    assert_eq!(
        first.as_str(),
        "long heap-backed shared document exceeding inline smolstr"
    );
    assert_eq!(
        allocations(|| {
            let second = snapshot.shared_text();
            let alone = snapshot.text_alone().shared_text();
            assert!(std::ptr::eq(
                first.as_str().as_ptr(),
                second.as_str().as_ptr()
            ));
            assert!(std::ptr::eq(
                first.as_str().as_ptr(),
                alone.as_str().as_ptr()
            ));
        }),
        0,
        "repeated shared_text and text_alone reads allocate nothing"
    );

    snapshot.replace(0..4, "next", &mut orphans);
    let updated = snapshot.shared_text();
    assert_eq!(
        updated.as_str(),
        "next heap-backed shared document exceeding inline smolstr"
    );
    assert!(!std::ptr::eq(
        first.as_str().as_ptr(),
        updated.as_str().as_ptr()
    ));
}
