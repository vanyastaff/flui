//! [`TextEdit`]: the one stretch two texts differ in.

use flui_foundation::TextEdit;

/// An edit is cut at whole characters of both texts, whatever their bytes share,
/// and one far into a text is found as one at its start is.
#[test]
fn an_edit_is_the_stretch_between_what_two_texts_share() {
    let filler = "z".repeat(700);
    let passage: String = (0..200)
        .map(|n| char::from(b'a' + (n % 23) as u8))
        .collect::<String>()
        .repeat(3);
    for (old, new, removed, inserted) in [
        ("abc".to_owned(), "abXc".to_owned(), 2..2, 1),
        ("abc".to_owned(), "ac".to_owned(), 1..2, 0),
        ("aaa".to_owned(), "aa".to_owned(), 2..3, 0),
        (String::new(), "new".to_owned(), 0..0, 3),
        ("old".to_owned(), String::new(), 0..3, 0),
        // The bytes of these two differ in their last byte alone.
        ("\u{e9}".to_owned(), "\u{e8}".to_owned(), 0..2, 2),
        // And these two in their first.
        ("\u{e9}".to_owned(), "\u{129}".to_owned(), 0..2, 2),
        // What the old text starts with is what the new one ends with.
        (
            format!("{passage}{}", "1".repeat(passage.len())),
            format!("{}{passage}", "2".repeat(passage.len())),
            0..2 * passage.len(),
            2 * passage.len(),
        ),
        (
            format!("{filler}1{filler}"),
            format!("{filler}23{filler}"),
            700..701,
            2,
        ),
    ] {
        let edit = TextEdit::between(&old, &new).expect("the texts differ");
        assert_eq!(
            (edit.removed.clone(), edit.inserted),
            (removed, inserted),
            "{old:?} to {new:?}"
        );
        let mut edited = old.clone();
        let with = &new[edit.removed.start..edit.removed.start + edit.inserted];
        edited.replace_range(edit.removed, with);
        assert_eq!(edited, new);
        assert_eq!(TextEdit::between(&old, &old), None);
    }
}
