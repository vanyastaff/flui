//! `SharedText`: what a copy shares, and that it reads and compares as the text it is.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use flui_painting::typography::{InlineSpan, SharedText, TextSpan};
use rustc_hash::FxHashMap;

/// Whatever a text was made of, it reads, prints and compares as that text.
#[test]
fn a_shared_text_is_its_text() {
    let owned = "Paid".to_owned();
    for text in [
        SharedText::from("Paid"),
        SharedText::from(&owned),
        SharedText::from(owned.clone()),
        SharedText::from(Box::<str>::from("Paid")),
        SharedText::from(Cow::Borrowed("Paid")),
        SharedText::from(Arc::<str>::from("Paid")),
    ] {
        assert_eq!(text.as_str(), "Paid");
        assert_eq!((text.len(), text.as_ref()), (4, "Paid"));
        assert_eq!(format!("{text} {text:?}"), "Paid \"Paid\"");
        assert_eq!(String::from(text.clone()), "Paid");
        let (same, other) = ("Paid", "Sent");
        let other_owned = other.to_owned();
        assert_eq!(
            [text == same, same == text, text == *same, *same == text],
            [true; 4]
        );
        assert_eq!([text == owned, owned == text], [true; 2]);
        assert_eq!(
            [text == other, other == text, text == *other, *other == text],
            [false; 4]
        );
        assert_eq!([text == other_owned, other_owned == text], [false; 2]);
    }
    assert_eq!(SharedText::from('é'), "é");
}

/// An `Arc<str>` is taken and given back as it is, a clone counts a holder, and every empty text is
/// one.
#[test]
fn a_copy_shares_the_string() {
    let given = Arc::<str>::from("Paid");
    let text = SharedText::from(Arc::clone(&given));
    let copy = text.clone();
    assert!(Arc::ptr_eq(text.as_arc(), &given) && Arc::ptr_eq(copy.as_arc(), &given));
    assert!(Arc::ptr_eq(&Arc::<str>::from(copy), &given));
    let empty = [SharedText::from(""), SharedText::from(String::new())];
    assert!(Arc::ptr_eq(empty[0].as_arc(), empty[1].as_arc()));
}

/// The plain text of one span is the span's own string; that of several is their texts joined.
#[test]
fn a_lone_span_lends_its_string_as_the_plain_text() {
    let text = SharedText::from("Paid ");
    let lone = InlineSpan::from(TextSpan::new(text.clone()));
    assert!(Arc::ptr_eq(lone.to_plain_text().as_arc(), text.as_arc()));
    let several = TextSpan::new(text).with_child(TextSpan::new("today"));
    assert_eq!(several.to_plain_text(), "Paid today");
    assert_eq!(TextSpan::default().to_plain_text(), "");
}

/// A text is serialized as a plain string, whichever type a document was written from.
#[cfg(feature = "serde")]
#[test]
fn a_span_keeps_its_text_through_serde() {
    let span = TextSpan::new("Paid").with_child(TextSpan::new("today"));
    let written = serde_json::to_value(&span).expect("a span serializes");
    assert_eq!(written["text"], "Paid");
    let read: TextSpan = serde_json::from_value(written).expect("a span reads back");
    assert_eq!(read, span);
}

/// A table keyed by texts is asked with a plain `&str`.
#[test]
fn a_table_of_texts_is_asked_with_a_str() {
    let hashed =
        FxHashMap::from_iter([(SharedText::from("Paid"), 1), (SharedText::from("Sent"), 2)]);
    let sorted = BTreeMap::from([(SharedText::from("Paid"), 1), (SharedText::from("Sent"), 2)]);
    let asked = ["Paid", "Sent", "Late"];
    assert_eq!(
        asked.map(|text| hashed.get(text).copied()),
        [Some(1), Some(2), None]
    );
    assert_eq!(
        asked.map(|text| sorted.get(text).copied()),
        [Some(1), Some(2), None]
    );
}
